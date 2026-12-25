# W6-ACC2 port record: campaign model, rows and verdicts

- Start: Fri Dec 25 13:12:37 UTC 2026

Ported by three writers (model and scope verdict; requirement rows; visual conformance and device run).
Recorded with Node 26.15.0. Every test has a row in `fixtures/sb-acceptance/W6-ACC2/ported-tests.txt`.

"Verdict and gate corpora" is read as the recorded cases of the functions that judge, attribute, close
and refuse, replayed from `cases-verdict.json`, `cases-rows.json`, `cases-view.json` and their held-out sets.

## Model, scope contracts and scope verdict

| original | port (under `src/campaign/`) |
|---|---|
| `types.ts` (812) | `types.rs` (the names, and the play-through records W6-ACC1 declared), `model.rs`, `plan_schema.rs`, `build_evidence.rs`, `ids.rs` |
| `scope-types.ts` (606) | `scope_types.rs`, `scope_types/types/{ledger,check,run,writer,judge,record}.rs` |
| `scope-verdict.ts` (581) | `scope_verdict.rs` |

Await points: no file here has an `async` function. `AcceptanceAuthorLike` and `AcceptanceSuiteRunner` are
contracts only.

Left out, each checked with `grep -rn <name> src scripts`:
- `reconcileDeferred` [W6-05]: only its declaration and one comment in `types.ts`.
- `acceptanceFile`, `timeBoxSplitFrom` [W6-22]: declared in `types.ts`, assigned once each in `campaign-manager.ts`,
  read nowhere. No reader of stored milestone rows is in this unit, so reading rows that carry any of the three
  keys is for the unit that ports the campaign storage.

Where the shape differs:
- The planned `campaign::evidence` is `build_evidence.rs`: `evidence/` already holds W6-ACC1's producer evidence.
- `CampaignMilestone` is `spec`, `status`, `evidence` (what attempts left) and `budgets`; `Campaign` keeps its
  delivery counters in `delivery`. The structs keep no key order and no unknown keys; the storage unit decides both.
- The clock and `Math.random` of `generateCampaignId` are passed in.
- `GreenInput` holds what a stored input may lack: `integrity` and each gate are optional, `worst` too, and
  `terminal_keys` keeps only readable keys. An outcome nobody defined has no value; a reader takes it as
  `unmeasured`, which the judge treats the same way.
- `legacy_run_integrity` takes a decoder whose items are `Into<Option<TerminalKey>>`; `system_stamps_in` fits.
- The `scope-verdict` case that reads the source text checks `scope_verdict.rs`'s imports and banned calls.
- New dependencies of the crate: `sb-budget`, `sb-config`, `sb-contracts`, `sb-rt`, `async-trait`, `base64`.

Lower-crate additions: none.

## Requirement rows

Source: src/campaign/requirement-rows.ts (lines 1-1675 ported). Rust: campaign/requirement_rows.rs + requirement_rows/.
Files/lines:
    39 rust/crates/sb-acceptance/src/campaign/requirement_rows.rs
   332 rust/crates/sb-acceptance/src/campaign/requirement_rows/assemble.rs
   213 rust/crates/sb-acceptance/src/campaign/requirement_rows/classify.rs
   197 rust/crates/sb-acceptance/src/campaign/requirement_rows/document.rs
   307 rust/crates/sb-acceptance/src/campaign/requirement_rows/ownership.rs
   320 rust/crates/sb-acceptance/src/campaign/requirement_rows/quantity.rs
   432 rust/crates/sb-acceptance/src/campaign/requirement_rows/quoted.rs
    86 rust/crates/sb-acceptance/src/campaign/requirement_rows/text.rs
   115 rust/crates/sb-acceptance/src/campaign/requirement_rows/vocabulary.rs
   383 rust/crates/sb-acceptance/src/campaign/requirement_rows/words.rs
   117 rust/crates/sb-acceptance/src/campaign/requirement_rows/extract/claims.rs
   455 rust/crates/sb-acceptance/src/campaign/requirement_rows/extract/labels.rs
    33 rust/crates/sb-acceptance/src/campaign/requirement_rows/extract/mod.rs
   126 rust/crates/sb-acceptance/src/campaign/requirement_rows/extract/screens.rs
    86 rust/crates/sb-acceptance/src/campaign/requirement_rows/extract/sentences.rs
    30 rust/crates/sb-acceptance/src/campaign/requirement_rows/extract/tables.rs
  1311 rust/crates/sb-acceptance/tests/requirement_rows.rs
   400 rust/crates/sb-acceptance/tests/replay_rows.rs
  4982 total

Module split: as planned, plus text.rs (UTF-16 string calls) and words.rs (the word lists, generated from the source arrays).

Await points: original 1 (`await ask(...)` per chunk in proposeRowsAddOnly); port 1 (`start(ask(..)).await`). No other function is async.

Left out: rowsToGaps (lines 1677-1680), for the coverage queue [W6-05]. `grep -rnw rowsToGaps src scripts`, tests aside, finds only its definition.
Test cases: 44 titles; 43 Rust tests; one rowsToGaps case dropped (only filters), the other re-pointed to what it asks of assignOwners (ported-rows.txt).
Added test: assign_owners_leaves_its_input_alone.

Recorded: 918 cases + 918 held-out (SB_SEED=91377, recorded after the port matched; passed first time). CompleteText system and user texts compared in order.

Shared type change (additive): RequirementBounds::Range.hi_first: the original's claim object holds `hi` before `lo` when the maximum is read first.

Shape differences:
- byMilestone is a Vec<(id, rids)> in the order a JS object would list its keys.
- RequirementRow keeps no property order: after assignOwners the original holds `owner`, and a plan's `excludedBecause`, as the last keys. A later unit that writes the ledger as JSON must decide this (the replay reorders in its own converter).
- requirementLedgerFrom takes ApprovedDocument (From<&Campaign>); CompleteText is an Rc<dyn Fn(&str, JsString) -> LocalFuture>; propose_rows_add_only takes owned arguments so a caller can start it.
- Exports return Result<_, JsError> (pattern and splitter errors).

Lower-crate additions: none.

## Visual conformance and device run

### Files / lines
- src/campaign/visual-conformance.ts (643) -> visual_conformance/look_description.rs (239), frame_select.rs (99), judge.rs (266), acceptance.rs (262, incl. the declared types)
- src/campaign/device-run.ts (418) -> device_run.rs (929, incl. the declared types)
- Tests: tests/device_run.rs (23), visual_conformance.rs (22), visual_conformance_usage.rs (5), replay_view.rs (2: 2088 recorded + 2088 held-out cases, Node 26.15.0, seeds 8117 and 52963; held-out recorded after the port matched; its first replay failed only in the harness, where the two replay tests shared the process's log ring, so they now run one at a time. No product file changed after it was recorded)
- Fixtures: W6-ACC2/{record-view.ts, cases-view.json, heldout-view.json, ported-view.txt}
- Cargo.toml: added dependency base64 = "0.22" (Cargo.lock with it). No lower-crate additions.

### Await points (original -> port)
| async | original | port |
|---|---|---|
| judgeVisualConformance | billedChat | billed_chat(..).await (1) |
| runDeviceStage | installOne per artifact; onSimulatorExport | start(install_one).await; start(on_simulator_export).await |
| installOne | ticketed | (ticketed)(..).await |
| installOne's run callback | installer.install | installer.install(..).await inside start() |
| onSimulatorExport | ticketed; installOne | (ticketed)(..).await; start(install_one).await |
| its run callback | source.build | build(..).await inside start() |

`await` of an inline `async { }` block in install_one (the try block) adds no turn.

### Left out
- renderVisualConformance: `grep -rn renderVisualConformance src --include=*.ts` outside tests finds only its definition. Its three test cases exercise the live judge and are kept, asserting render_visual_acceptance where they read the rendered text.
- Device-run test assertions that need core/bootstrap-stages/stage-runtime.ts (W10): looksLikePlayer (first case), parsePlayerBuildOutput (the Simulator-SDK case). Listed in ported-view.txt.

- The process ledger and daily-token counter the usage tests drive (agent-core accounting, a later unit): a stand-in in tests/visual_conformance_usage.rs and replay_view.rs; dailyTokens is not asserted.

### Shape differences
- DeviceInstaller.install / a simulator build return sb_rt::Task (the call is made at once). simulatorExport? is a trait method with a None default.
- The generic `ticketed<T>` is a closure over TicketRequest {Install(InstallBinding), SimulatorBuild} and TicketValue {Install, Build}; a ticket answering the other kind (impossible in TS) fails as a not-tried / not-made run.
- Optional fields are Option. LookRecord borrows the two milestone fields delivery_visual_block reads.
- The structs keep no key order, and a fixed field order cannot reproduce the original's: it depends on the path. VisualConformance: not-checked {status, reason, detail, framePath?, provider?}, checked {status, detail, matches?, framePath, provider}. VisualAcceptance: accepted {status, detail, ...}, refused {status, detail, unresolved?, ...}, not-measured {status, reason, detail, ...}. A device run: {platform, artifactPath, note?, target?, targetKind?, screenshot?, watchedSeconds?, status, detail, lines?}, then simulatorSdk?, chosenPlatform?; after a simulator export onSimulatorExport comes after those of the second run, and note keeps its place if that run had one and is appended otherwise. Whoever writes these into the campaign file has to decide. The replay sorts keys on both sides.

### System-dependent results
The frame walk and the screenshot path use the disk's own answers; recorded names differ in more than letter case and no clipped text holds a temp path, so no macOS file is recorded (not run on macOS).
