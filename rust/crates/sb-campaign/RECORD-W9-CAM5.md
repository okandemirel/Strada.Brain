# Port record: W9-CAM5 (campaign manager, part 4)

- Start: Wed Dec 30 14:51:01 UTC 2026

## What was ported
`src/campaign/campaign-manager.ts` lines 8096-8176 and 8465-10927, into
`src/campaign/campaign_manager/delivery/`, one module per concern of the class:

| File | Lines | Holds |
|---|---|---|
| `mod.rs` | 54 | module lines and three small helpers |
| `gdd.rs` | 376 | the run's design document: text, drift, amendment, finding, reading, saving |
| `ticket.rs` | 280 | `underTicket` and the run ids |
| `gates.rs` | 867 | capture, structure, suite, compile, placeholder art, runtime and prose measurements |
| `claims.rs` | 112 | GDD claims, the reviewed ledger, stored checks |
| `coverage.rs` | 1091 | open requirements, remediation sprints, their scheduling |
| `review.rs` | 239 | the independent review |
| `report.rs` | 831 | the delivery report |
| `package.rs` | 350 | the delivery package: stored, described |
| `package_read.rs` | 21 | the one-revision package read [W9-13], alone so it can be removed |
| `history.rs` | 243 | how-to-run, project history, the setters |
| `cam4.rs` | 169 | the calls into part 3, one `call_` each, with their test stand-ins |

Tests: `delivery/tests.rs` replays `fixtures/sb-campaign/W9-CAM5/part4.json` (49 scenarios,
recorded by `record-part4.ts` from the original); `delivery/tests_ported.rs` holds the original
cases that earlier units left for these lines. `ported-tests.txt` lists the original cases that
reach this part.

## Changes outside this unit's files (all additive)
- `sb-codeintel`: `intelligence::framework::process` is public, and `exec_file_sync` with it.
- `sb-acceptance`: `read_scenarios` is public and re-exported.
- `sb-campaign`: `campaign_manager/mod.rs` declares `delivery`; `stubs_cam5.rs` keeps only the two
  types its methods stood on (`Amended`, `NamedGdd`); `Cargo.toml` adds `sb-codeintel` and
  `getrandom`.

Four differences the port first had, closed in the code of the units that own it. Each has a
scenario in `part4.json` that fails without the change.

| Difference | Change |
|---|---|
| The stored gate record of a new review had `mode` last | `sb-acceptance` `ReviewGate` has `mode_first`: a record a review made is written with `mode` first, as `reviewGateRecord` orders it; one read from storage keeps `mode` last, as the original's parser rebuilds it (`campaign_storage/repo.rs`, `campaign_report_parsers.rs`) |
| A review row id cut through a surrogate pair was stored with U+FFFD | `sb-acceptance` `ReviewGate.reopened` and `added` are `Vec<JsString>` (not additive: a field type; the users are `campaign_report_parsers.rs` and two files here) |
| A stored compile verdict lost its receipt | `sb-acceptance` `CompileVerdict` has `receipt`, the codec reads and writes it, and `codec/merge.rs` takes a changed verdict whole, as the assignment does, so its key order is the new one; `tests/w6b/mod.rs` reads the field |
| The receipt of a failed player run was lost | `sb-campaign` `manager.rs`: `RunPlayer` now fails with `PlayerFailure { error, receipt }` (not additive: an error type; `?` on an `AppError` still converts into it); `ticket.rs` hands it to the ticket |

Part 3 calls `RunPlayer`. Its `?` on the call converts through `From<PlayerFailure>`, but a test
runner of its own that returns an `AppError` needs `.into()`.

## The merge with part 3 (W9-CAM4)
- `delivery/cam4.rs` no longer holds stubs: each `call_` reaches part 3's method. `RepoState` is
  part 3's.
- `part3_calls.rs` no longer holds stubs: each `call_` reaches the method of this unit.
  `under_ticket` there converts part 3's binding into `delivery/ticket.rs`'s, and its work fails
  with `TicketFailure`, so the receipt of a failed player run reaches the ticket through part 3's
  round loop. Part 3's call sites in `scope_measure.rs`, `scope_gate.rs` and `player_runs.rs` use
  the `call_` names.
- One scope ledger: part 3's `scope_ledger`. `reviewed_ledger` was the same function and is gone.
- [W9-12] the blocking git probes are not ported, so what called them here awaits the other
  copies: `tree_for_closure`, `open_requirements_by_resolver`, `store_delivery_package`, and
  through it `build_delivery_report` (and `OtherParts::build_delivery_report`, and its caller in
  `revive_scheduler.rs`). The report is built before the await; only the package line waits for
  the commit id.
- `measure_gdd_claims` takes the live campaign, which part 3 reads the verified sessions from.
- `codec/merge.rs`: one list of verdicts assigned whole, both units' entries in it.
- Part 3's tests changed where the types did: `tests_part3.rs` (its player's error converts into
  `PlayerFailure`; `build_delivery_report` of its stand-in is async) and `tests_manager.rs` (the
  latter async).
- The `ticket` step of `part4.json` now goes through part 3's entry, `call_under_ticket`, so the
  binding and the receipt cross the conversion. Part 3's three bindings (suite, build,
  play-through) pass no `processOwned`, `ownsProcess` or medium list in the original, and the
  conversion's defaults match. The device runs of the settle (W9-CAM3) take their binding from
  the device module: they should call `under_ticket` of `delivery/ticket.rs` with the whole one.
- The cases W9-CAM4 lists as `left: a whole-manager flow` need submit and settle, so they wait for
  W9-CAM3; none waited for part 3 alone.

## Left out, with its proof
- `amendGdd` [W9-14]: `grep -rn "\.amendGdd(" src | grep -v test` prints nothing. Its test calls
  belong to `amendApprovedGdd`.

## Folded or kept apart [W9-16]
Proof run: `sed -n '756,775p;5881,5885p;9766,9771p;2118,2125p;3386,3393p;3581,3587p;3799,3805p;3041,3046p;1864,1869p;8519,8532p;10462,10469p' src/campaign/campaign-manager.ts`.
- `reviewedLedger` and `scopeLedger` are one function, `scope_ledger` of part 3: they differ only
  where the gate mode is unset, and the port resolves the mode when the manager is built.
- The capture directory walk of `freshCaptureEvidence` and `countCaptureFiles` is one function
  (`each_capture_file`); a device-capture folder has no capture extension, so both read the same.
- `rootOf` and `lineageRootOf` differ when the lookup throws; both outcomes are kept.
- `coverageGapOf` is `coverageRequirementOf(m).text`.

## Kept as is from the owner's list
- [W9-13] `readDeliveryPackage` has no caller; it is in `delivery/package_read.rs`.

## Await points
In the order of the original's `await`s; every other method of this part is synchronous.

| Function | Awaits |
|---|---|
| `tree_for_closure` | revision, repository state, then dirtiness (not without a repository) [W9-12] |
| `store_delivery_package` | the revision, after the package is stored and before the history is written [W9-12] |
| `build_delivery_report` | `store_delivery_package`, its last step |
| `open_requirements` (also) | `tree_for_closure`, before anything is judged [W9-12] |
| `open_requirements_by_resolver` (also) | `tree_for_closure`; after the judgement, revision and dirtiness again, or repository state where there is no git; dirtiness once more for the reason [W9-12] |
| `audit_remediation` (also) | `tree_for_closure`, before the audit [W9-12] |
| `open_requirements` | the resolver for the repair ids (returned early), or for the unbound ones; neither when nothing is to be asked |
| `open_requirements_by_resolver` | the coverage judgement (`judge_repairs`) once |
| `judge_repairs` | the planner's `resolve_coverage_gaps`, started under the campaign's billing |
| `build_coverage_remediation` | the audit (`audit_remediation`) once |
| `audit_remediation` | the planner's `audit_coverage`, started under the campaign's billing |
| `start_resolver` | `open_requirements_by_resolver`, started |
| `measure_delivery_suite` | the suite runner inside `under_ticket`, then the ticket |
| `measure_compile` | the compile verifier inside `under_ticket`, then the ticket |
| `gather_independent_review` | the reviewer, started |
| `under_ticket` | with no campaign: the run (with no ledger it throws). Otherwise: repo state, dirtiness, revision (each before), the digest, the run, repo state, revision, dirtiness (each after), the digest again |

## Not proven here, and open
- A `milestones_json` value of the wrong type is dropped or replaced by the typed codec, where the
  original reads it as it lies.
- Two milestones with one id (only a damaged row holds them): the port acts on the first.
- macOS was not run.

## Proof
- Three of the scenarios let part 3 answer for itself over a real repository (clean, with
  untracked files, none). They run on the real clock, so on both sides time offsets are dropped,
  and so is the no-git fingerprint, which reads each file's ctime.
- Recorded cases: 49 scenarios in `part4.json`, equal on both sides. Record from the repository
  root with Node 26.15.0 after `npm ci`:
  `node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-campaign/W9-CAM5/record-part4.ts rust/fixtures/sb-campaign/W9-CAM5/part4.json`
  (`make-scenarios.py` writes `scenarios.json`). The report and how-to-run texts are compared byte
  for byte.
- One thing is not compared as recorded: the key order of a compile verdict that a step returns
  (the recorder puts it into one order). The stored rows are compared as they are.
- Under load (4 cores, load average 34): a new recording was byte-identical and the replay passed
  three times. A recording with the pinned clock in the past is identical too, and the replay
  passes under a global git configuration that changes git's defaults (the replay runs itself
  again with no global or system git config, as it was recorded).
- Independent check: 226 further scenarios of the checker's own on both sides, and a branch by
  branch read. No difference that could be repaired inside `sb-campaign`; the open ones are in the
  list above. Nothing was changed by it. It ran before the four differences were closed and
  before part 3 was merged, so it covers neither.
- Workspace, on the final tree with W9-CAM4 merged: `cargo fmt --check` and
  `cargo clippy --all-targets -- -D warnings` clean; `cargo test --no-fail-fast` 15052 passed,
  0 failed, 13 ignored; `provider-key-literals.test.ts` 3 passed.
- `node scripts/ci/gates.mjs`: typecheck, repo map and test integrity pass. Two gates fail here
  without a file of this unit being involved (it changes nothing under `src/`, `scripts/`, `docs/`):
  `contract detectors` (3 cases of `fix-guarded.test.ts`) and `fix guarded` (fix commits inherited
  from the base). None of this unit's commits is a fix commit.
- End: Wed Dec 30 22:05:02 UTC 2026
