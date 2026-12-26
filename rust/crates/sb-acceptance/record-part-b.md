## Writer B: play-through, scope report, requirement ledger, review findings

### Files (TS lines -> Rust, lines)

| original | lines | port (`src/campaign/`) | lines |
|---|---|---|---|
| playthrough-scenarios.ts | 262 | playthrough_scenarios.rs | 474 |
| playthrough-verdict.ts | 440 | playthrough_verdict.rs | 607 |
| scope-report.ts | 604 | scope_report.rs (facade), scope/{mod,rows,report,waiver,rejudge}.rs | 19 + 1322 |
| requirement-ledger.ts | 419 | requirement_ledger.rs | 640 |
| review-findings.ts | 284 | review_findings.rs | 441 |

`clip` is `scope_verdict::clip` in scope/ and review_findings (W6-16).

### Left out, with proof

- `acceptanceTestRows` (scope-report.ts 62-69): `grep -rnw acceptanceTestRows src scripts` finds its
  definition and `campaign-scope-report.test.ts` only, which is not one of this unit's tests.
- `PlaythroughScenarioRecord` (playthrough-scenarios.ts 75-78): a type that
  `grep -rnw PlaythroughScenarioRecord src scripts` finds at its definition only.

### Await points

| original | await | port | await |
|---|---|---|---|
| `completeLedgerByModel` | `proposeRowsAddOnly` | `complete_ledger_by_model` | `start(propose_rows_add_only(..))` |

No other function of these files is async, on either side.

### Shapes

- The clock is passed in (`now_ms` of `read_playthrough_verdict`).
- Functions that run a regular expression or format a date return `Result`; an invalid time is
  `RangeError: Invalid time value`, as `toISOString` throws.
- The platform path rules are a struct of two functions (`POSIX_RULES`, `WIN32_RULES`,
  `HOST_RULES`) in place of Node's `path` objects.
- `describe_ledger_read` takes the milestone ids.
- `ReviewGateRecord` holds UTF-16 texts; `model::ReviewGate` holds `String`.

### Proof

- `fixtures/sb-acceptance/W6-ACC4/record-b.ts` records the originals at their public surface:
  `cases-b.json`, and `heldout-b.json` (`SB_SEED=51973`), recorded after the port matched.
  Replayed by `tests/replay_w6b.rs`. The `model` cases compare the order and bytes of every
  prompt sent.
- `cases-b-rejudge.json` (the same script, into a file named *rejudge*): `rejudge` over stored
  verdicts. It needs `codec::decode_green_input`; its test in `tests/replay_w6b_rejudge.rs` is
  ignored until the codec is merged.
- Test counterparts: `fixtures/sb-acceptance/W6-ACC4/ported-tests-b.txt`.
