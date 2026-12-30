# Port record: W9-CAM5 (campaign manager, part 4)

- Start: Wed Dec 30 14:51:01 UTC 2026

## What was ported
`src/campaign/campaign-manager.ts` lines 8096-8176 and 8465-10927, into
`src/campaign/campaign_manager/delivery/`, one module per concern of the class:

| File | Lines | Holds |
|---|---|---|
| `mod.rs` | 53 | module lines and three small helpers |
| `gdd.rs` | 376 | the run's design document: text, drift, amendment, finding, reading, saving |
| `ticket.rs` | 264 | `underTicket` and the run ids |
| `gates.rs` | 867 | capture, structure, suite, compile, placeholder art, runtime and prose measurements |
| `claims.rs` | 125 | GDD claims, the reviewed ledger, stored checks |
| `coverage.rs` | 1088 | open requirements, remediation sprints, their scheduling |
| `review.rs` | 239 | the independent review |
| `report.rs` | 832 | the delivery report |
| `package.rs` | 350 | the delivery package: stored, described |
| `package_read.rs` | 21 | the one-revision package read [W9-13], alone so it can be removed |
| `history.rs` | 243 | how-to-run, project history, the setters |
| `cam4.rs` | 253 | the calls into part 3 (W9-CAM4) as stubs that panic, with their test stand-ins |

Tests: `tests.rs` (1433 lines) replays `fixtures/sb-campaign/W9-CAM5/part4.json` (42 scenarios,
recorded by `record-part4.ts` from the original); `tests_ported.rs` (642 lines) holds the original
cases that earlier units left for these lines. `ported-tests.txt` lists every original case that
reaches this part.

## Changes outside this unit's files (all additive)
- `sb-codeintel`: `intelligence::framework::process` is public, and `exec_file_sync` with it.
- `sb-acceptance`: `read_scenarios` is public and re-exported.
- `sb-campaign`: `campaign_manager/mod.rs` declares `delivery`; `stubs_cam5.rs` keeps only the two
  types its methods stood on (`Amended`, `NamedGdd`); `Cargo.toml` adds `sb-codeintel` and
  `getrandom`. No signature of part 2 changed.

## Left out, with its proof
- `amendGdd` [W9-14]: `grep -rn "\.amendGdd(" src | grep -v test` prints nothing. Its test calls
  belong to `amendApprovedGdd`.

## Folded or kept apart [W9-16]
Proof run: `sed -n '756,775p;5881,5885p;9766,9771p;2118,2125p;3386,3393p;3581,3587p;3799,3805p;3041,3046p;1864,1869p;8519,8532p;10462,10469p' src/campaign/campaign-manager.ts`.
- `reviewedLedger` and `scopeLedger`: they differ only where the gate mode is unset (the default).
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
- Part 3's methods are stubs (`cam4.rs`). Whoever merges part 3 second removes them. On its branch
  `projectRevision` became async, which changes the callers here.
- The stored gate record of an independent review has `mode` last where the original has it first
  (`sb-acceptance`, `campaign_storage/repo.rs`); the replay puts `mode` last on both sides.
- The same store holds review row ids as `String`, so an id whose 160-unit cut splits a surrogate
  pair is stored with U+FFFD; the original keeps the half. The fix changes a type of `sb-acceptance`.
- `CompileVerdict` of `sb-acceptance` has no `receipt` field and writes one key order; the original
  stores the receipt. The replay compares a returned verdict in one fixed order.
- A `milestones_json` value of the wrong type is dropped or replaced by the typed codec, where the
  original reads it as it lies (and its report may throw).
- Two milestones with one id (only a damaged row holds them): the port acts on the first.
- The run player's error type carries no receipt, so a producer-failure receipt from it is not kept.
- macOS was not run.

## Proof
