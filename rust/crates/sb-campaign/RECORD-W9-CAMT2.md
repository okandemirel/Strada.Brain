# Port record: W9-CAMT2, `campaign-manager.test.ts`, lines 4005-8049

All 104 cases are Rust tests in `src/campaign/campaign_manager/tests_camt2/`, one function per case,
listed in `rust/fixtures/sb-campaign/W9-CAMT2/ported-tests.txt`. None is left out, weakened or
skipped. The port found no porting error in product code.

## Files

| file | lines |
|---|---|
| `tests_camt2.rs` | 16 |
| `tests_camt2/cancel.rs` | 376 |
| `tests_camt2/catalogue.rs` | 316 |
| `tests_camt2/closure.rs` | 792 |
| `tests_camt2/coverage.rs` | 291 |
| `tests_camt2/delivery.rs` | 430 |
| `tests_camt2/gdd.rs` | 474 |
| `tests_camt2/intake.rs` | 201 |
| `tests_camt2/ladder.rs` | 692 |
| `tests_camt2/players.rs` | 827 |
| `tests_camt2/receipts.rs` | 394 |
| `tests_camt2/report.rs` | 69 |
| `tests_camt2/support.rs` | 1414 |

The original range is 4045 lines. `support.rs` holds the helpers of lines 1-251 and the fakes; it is
this unit's own, written while no support module had been merged. `tests_camt1_support.rs` and
`tests_camt3_support.rs` reached `feat/rust-next` afterwards. **Not done:** this unit was not moved
onto one of them.

## Changes outside the unit's own files

- `campaign_manager/mod.rs`: the `mod tests_camt2;` line, test builds only.
- `delivery/gates.rs` and `delivery/mod.rs`: unchanged. The original's spy on
  `measurePlaceholderArt` is the `probes.placeholder_art` seam that reached `feat/rust-next` first.
- No lower crate changed. No new dependency.

## Where a case is driven differently from the original

- "a tree EDITED during the audit closes nothing": the blocking git probes are not ported (the
  W9-CAM4 and CAM5 records), so a settlement awaits between persisting and its last write. The driver
  awaits the campaign's settlement task once the state leaves `executing`.
- The `amend gdd` message carries `user_id` "u", the campaign's owner: the Rust message always has
  one, the original's object had none.
- `amendGdd` is `amend_approved_gdd(id)` mapped to the hash.
- `measure_player_run` finds the milestone by id on the campaign (the original passes the object), so
  one catalogue case also puts that milestone on the campaign.
- Cases that wait in the original for a fixed time wait for the state instead (up to 60 s). The one
  negative check that sleeps 400 ms also awaits the settlement task.
- The title's "31" and "151" are words in the function names.

## Check of the port

Every case was read beside its original. These assertions or inputs were weaker than, or different
from, the original's and now agree with it; none needed a change in product code:

- `intake.rs`: the unreadable-queue case asserts that the saved flag survives a reload.
- `closure.rs`: the case that ends "and delivers" asserts `delivery_reported`; two managers use the
  original's compile answer (`errors: 0`).
- `catalogue.rs`: session specs, session indices and artifact paths are compared whole, absent values
  included; the fake player answers with an empty result, not with none.
- `players.rs`: a row the original leaves without `ok` has none.
- `coverage.rs`: a sleep the original does not have is gone from the fingerprint case.
- `gdd.rs`: the original's chat id, one temporary folder, and the campaign as intake returned it.
- Repeated driving helpers are one each in `support.rs`; three unused ones are gone.

Held-out inputs, run through both sides with drivers that are not kept: 41 whole campaigns (coverage
rounds, resolver answers, missing or failing tools, red and foreign players, targets, test records,
cancellations, chat commands, document changes, git trees) and 534 single calls (requirement keys,
proof wording, player run specs, session batches, gap sprints, structure, reports, intake paths).
Prompts, messages, call order, cancellations, database rows and files were equal in both, leaving
out clock readings, random ids, digests of files that hold a clock reading, and commit hashes. The
fake builder on both sides answers with its fields in the production builder's order.

Product mutations were tried one at a time and restored; the suite fails under nine of them.

## Cases an earlier unit had ported

13 cases of the range were already replayed or tested by W9-CAM2 and W9-CAM4 (named per case in
`ported-tests.txt`). The unit's text says such cases are compared with the original, not written
again. They were written again all the same, as whole cases through the manager; the earlier ports
are unchanged.

## Left lists of earlier units

The `left` entries in `rust/fixtures/**/ported-tests.txt` whose titles fall in this range are closed
by the cases above. Entries that name other test files, or lines outside the range, are not this
unit's. No case of the range needs the boot stage's evidence builder (W10-BOOT3), and none reads
TypeScript source text.

## Platforms

One list for Linux and macOS. The symlink helper is `std::os::unix`. The git cases run the real
`git` in a temporary folder with no remote. macOS was not run here.

## Await points

Every async function of the unit is a test helper or a fake; none is in a product build. In order of
first appearance (`wait!` is the 60 s state wait):

`cancel.rs`
- `started`: wait_submitted

`catalogue.rs`
- `measure`: measure_player_run

`closure.rs`
- `run_to_spent_remediation`: to_final → wait_submitted
- `leaves_executing`: wait! → settling
- `on_a_clean_checkout`: wait_submitted

`coverage.rs`
- `open`: open_requirements

`delivery.rs`
- `complete_final_until`: wait!
- `leaves_settled`: leaves_executing
- `measured_by`: measure_build

`ladder.rs`
- `gives_up`: wait!

`support.rs`
- `wait_for`: sleep
- `sleep`: sleep
- `to_final`: wait_submitted
- `rounds`: wait!

## Gates

On a tree that holds `origin/feat/rust-next` at d10be27db (Linux, Node 26.15.0, git 2.43.0). The
W9-CAM3 branch was merged too. The last merge conflicted in `mod.rs` and `delivery/gates.rs`, so the
gates were run again after it.

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`, whole workspace: clean.
- `cargo test -p sb-campaign`: passed (439 lib tests).
- `python3 ci/shard.py N 4`: parts 0, 1 and 2 passed (4294, 4604 and 4439 tests). **Part 3 is not
  green here**: 3526 tests passed and one program failed, `xtask` `fix_guarded_rewrite_test` (3
  tests). It needs git 2.44 or newer (`xtask/RECORD-W11-GATE1.md`); this machine has 2.43.0. This
  unit does not touch `xtask`.
- `npx vitest run src/tests/provider-key-literals.test.ts`: passed (run again after the last merge).
- The original `src/campaign/campaign-manager.test.ts`: 438 of 438 passed.
- The unit's 104 cases passed five runs in a row under 16 busy loops on 4 cores.

## Times

- Start: Thu Dec 31 00:04:26 UTC 2026
- End: Thu Dec 31 04:37:13 UTC 2026
