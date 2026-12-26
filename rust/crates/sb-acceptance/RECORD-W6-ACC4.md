# W6-ACC4 port record: storage, ledgers and reports

- Start: Sat Dec 26 06:39:59 UTC 2026

## Storage and report parsers

### Files

| Original (lines) | Port |
|---|---|
| `campaign/campaign-storage.ts` (1194) | `campaign/campaign_storage.rs` (facade), `campaign_storage/{schema,row,repo,acceptance_blobs,judgement_log,assumption_log,records}.rs`, `schema.sql`, `save.sql` (1675 lines with the facade, without the SQL) |
| `campaign/campaign-report-parsers.ts` (59) | `campaign_report_parsers.rs` (106) |

The statements in `schema.sql` and `save.sql` are the original's text.

### Left out, with proof (`grep -rnw <name> src scripts`)

- [W6-05] `hasActiveForProject` (`campaign-storage.ts` 961-974): its definition and
  `campaign-manager.test.ts` (a later unit's test) only.
- [W6-05] `deleteAcceptance` (653-656): its definition and `campaign-storage.test.ts` only. The case that
  calls it ("keys files by campaign and path ...") also checks replacing and keeping apart, so it is ported
  without the two delete calls.
- [W6-05] `acceptanceTestRows` (`scope-report.ts` 62-69): its definition and `campaign-scope-report.test.ts`,
  in a case that asks `CampaignManager` (W9).
- [W6-05] `NEGATIVE_CONTROL_SETTINGS_PATH`: its declaration only.
- [W6-05] `reconcileDeferred`: `types.ts` only (the field and a comment). Stored rows that carry the key read,
  and keep it when written back.
- [W6-05] `rowsToGaps`, `isCosmeticRewording`: their files are another unit's.
- [W6-16] `grep -rn -A3 "function clip" src/campaign`: `review-findings.ts`, `scope-report.ts`,
  `scope-settle.ts` and `scope-verdict.ts` hold the same text; here it is `scope_verdict::clip`.
  `acceptance-prompt.ts` flattens with its own `flat` and is W6-ACC3's.

### Await points

`campaign-storage.ts` and `campaign-report-parsers.ts` have no `async` or `await`. The port has no async
function; database work goes to the database thread through the synchronous handle of `sb-sqlite`.

### Shapes

- `StoredCampaign` is the typed `model::Campaign` with the stored JSON of `milestones` and `requirements`
  beside it (`Deref` to the campaign). A save merges the two, see the codec below.
- `StoredJudgement` keeps `mode` as text and the judgement and input as JSON.
- `JudgementEntry` carries `InputExtras` (`writtenAtMs`, `nodes`, `unverifiedNodes`), which the original
  stores and `GreenInput` does not hold.

### Differences

- A `state` column holding a word nobody defined reads as `failed`.
- A typed test reference drops keys it has no field for in a value built anew; a stored row keeps them.

- Text a number column holds reads as absent or 0, where the original passes it to the caller. A save that
  leaves the field so writes the text back, as the original does.
- A stored field of the wrong JSON type reads as absent, so a change that removes it finds nothing to remove
  and the stored value stays; the original deletes the key.
- Two milestones with the same id that read the same can trade the keys nothing reads when one save also
  moves them.
- Order of keys in a stored ledger row, never its content. The original's order follows the row's history:
  a key assigned later (`owner`, `last`, `waiver`, `excludedBecause`) lands at the end, and a reread builds
  the row anew. `RequirementRow` keeps no history: the port keeps the stored order of a row it read and writes
  `owner`, `waiver`, `last` in a new one. A verdict's `input_sha256` is taken over the text as written, so it
  can differ from Node's for such a row; each side reads the other's. `check-s.ts` compares the later saves of
  its ledger lives with keys sorted for this reason.

### Change to a lower crate

`sb-sqlite` (`src/thread.rs`), additive: `Db::open_existing(path, readonly)`, for the read-only open.

### Proof

`fixtures/sb-acceptance/W6-ACC4/record-s.ts` (Node 26.15.0, seed 5521) records the original storage and
parsers: `cases-s.json`, and `heldout-s.json` (`SB_SEED=771203`), recorded after the port was written. Replayed
by `tests/replay_w6s.rs`. `campaigns.db` is written by each side and read and written on by the other
(`driver-s.ts`, `tests/interop_w6s.rs`). Tests of the original: `ported-tests.txt`.

## Writer C: the campaign storage's JSON codec

`campaign_storage/codec.rs` and `codec/{ledger,judge,evidence,milestone,merge}.rs` (1585 lines). The original
has no codec: `campaign-storage.ts` casts what `JSON.parse` gives and stringifies what it is handed.

- Encoders write keys in the order the original's producers build each object, and omit what is absent.
- Decoders accept any JSON. A missing or wrong-typed field is absent or the type's default; arrays keep one
  element for each stored one. `reconcileDeferred`, `acceptanceFile` and `timeBoxSplitFrom` are not read.
- `merge(raw, base, mine)` is how a stored row is written back: unchanged parts keep the stored JSON, keys
  nothing reads stay, changed keys keep their place, new ones are appended. It recurses only where `base` and
  `mine` are both objects or arrays, so its depth is that of the types; no `DepthGuard`.

Recorded cases: `record-c.ts` writes `cases-c.json` (seed 4411) and `heldout-c.json` (`SB_SEED=987321`), Node
26.15.0, from the original producers (ledger and owners, judge, visual verdict, play-through reader, acceptance
run, device stage, phone build); `tests/codec_w6.rs` replays both byte for byte. The judge's input object is
written in the script in the order `campaign-manager.ts` builds it (that builder is not exported).

No async function, no await points.

Where the shape differs, because the merged types cannot hold it (a row that was read keeps it through `merge`;
a value built in Rust does not have it):

- `ScenarioPlaythroughEvidence.scenarios` is not part of `types::PlaythroughEvidence`.
- A judgement's input: `AcceptanceSource` has no `writtenAtMs`, and `GreenIntegrity` has no `nodes` or
  `unverifiedNodes`. The caller hands them over in `JudgementEntry.unjudged` (`InputExtras`); an entry
  appended without them lacks them, and its `input_sha256` then differs from Node's for the same settle.
- Milestone keys of a new object follow the construction order in the source; Node's order also depends on
  which later assignment came first.
- `encode_run` tells the early refusal's key order from the judged one by what the result holds.
- An enum word nobody defined reads as: kind `rule`, status `open`, outcome `unmeasured`, reason class
  `unmeasurable`, milestone status `pending`, writer independence `same-model`.

## Writer A: evidence ledger, artifact digest and layout, project identity, negative controls, worst performance

### Files

| Original (lines) | Port (lines) |
|---|---|
| `campaign/evidence-ledger.ts` (635) | `campaign/evidence_ledger.rs` (13, the facade), `evidence/ledger.rs` (340), `artifact/layout.rs` (266), `artifact/digest.rs` (407), `artifact/digest/coarse_clock_tests.rs` (180, tests) |
| `campaign/project-identity.ts` (224) | `project_identity.rs` (290) |
| `campaign/negative-controls.ts` (270) | `negative_controls.rs` (365) |
| `campaign/playthrough-worst-perf.ts` (31) | `playthrough_worst_perf.rs` (69) |

### Left out

- [W6-05] `NEGATIVE_CONTROL_SETTINGS_PATH` (`negative-controls.ts` 269-270): `grep -rnw
  NEGATIVE_CONTROL_SETTINGS_PATH src scripts` prints only its declaration.

### Await points

`project-identity.ts`, `negative-controls.ts` and `playthrough-worst-perf.ts` contain no `async` or `await`,
and their ports have no async function. `evidence/ledger.rs` and `artifact/layout.rs` are synchronous, as the
parts of `evidence-ledger.ts` they hold are. An `await` of a file-system call is one turn of the loop
(`io_turn`) after the call.

| Original (`evidence-ledger.ts`) | Port (`artifact/digest.rs`) |
|---|---|
| `artifactDigestAsync` 275: `await artifactFilesAsync` | `digest_of_async`: `artifact_files_async(..).await` |
| 283: `for await` over the chunks of a file | `digest_of_async`: `io_turn(piece).await`, once a chunk and once at the end |
| `artifactFilesAsync` 418: `await stat` of a listed file | `artifact_files_async`: `io_turn(digest_file(..)).await` |
| 432: `await walk` of the root | `walk_async(root, ..).await` |
| 433: `await stat` of the artifact | `io_turn(is_directory(artifact)).await` |
| 434: `await readdir` beside it | `io_turn(read_names(&dir)).await` |
| 435: `await walk` of a companion | `walk_async(..).await` |
| `walk` 424: `await stat` | `walk_async`: `io_turn(digest_file(..)).await` |
| 426: `await readdir` | `io_turn(read_names(..)).await` |
| 426: `await walk` of an entry | `grown(walk_async(..)).await` |

`grown` adds no turn: it gives each poll of a level of the recursion stack to run on.
`artifact_digest_async` only turns the error of `digest_of_async` into no answer, as the original's `catch`
does.

### Recorded and replayed

`rust/fixtures/sb-acceptance/W6-ACC4/record-a.ts` (Node 26.15.0), 1261 cases: identity reading and judging,
worst performance, artifact digests, manifests and layout roots over worlds built on disk, negative controls
with the reads they make, and ledger sessions. `cases-a.json` and `heldout-a.json` (`SB_SEED=911`, recorded
after the port was written) are replayed by `tests/replay_w6a.rs`; further seeds 5 and 77777 also matched
(`SB_HELD_OUT_A`). The evidence database is written by each side and read and written on by the other
(`driver-a.ts`, same test file).

### Differences

- A name on disk or in a manifest that is not UTF-8 is read lossily.
- A ledger row's `state` is kept as the text in the column.

### Tests of the original

Listed by name in `rust/fixtures/sb-acceptance/W6-ACC4/ported-tests.txt`.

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
  definition and `campaign-scope-report.test.ts` only; the case there asks `CampaignManager` (W9).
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
  verdicts. Decoded by `codec::decode_green_input`, replayed by
  `tests/replay_w6b_rejudge.rs`.
- Test counterparts: `fixtures/sb-acceptance/W6-ACC4/ported-tests.txt`.

## Checker

Compared with the original:

- Two more seeds of each author's script (31337 and 20261, `rejudge` included): all equal.
- `check-s.ts` (`check-s.json`, `tests/replay_w6s.rs`): milestones and ledgers whose parts are replaced by odd
  JSON (wrong types, `1e999`, `-0`, lone surrogates, `__proto__`, number-like and doubled keys, shuffled
  order), saved unchanged and after changes, removals, swaps and additions; stored verdicts with damaged
  columns and equal times; a ledger built, amended, waived and given new owners through a save and a load at
  each step.
- `check-b.ts` (`check-b.json`, `tests/replay_w6b.rs`): texts cut beside surrogate pairs, white space only one
  language trims, case folding, odd numbers and dates, long lists, nested and broken JSON tails.
- `check-a.ts` (`check-a.json`, `tests/replay_w6a.rs`): settings files that are folders, line ends and marks,
  odd keys and codes, ties in the worst performance, artifact names and manifests with unusual paths; two more
  seeds of ten times the cases matched.
- Further seeds of the first two scripts (`check-s.ts` 4 and then 2 of twelve times the cases, `check-b.ts` 6 of eight
  times) matched before they were set aside. The differences the first runs showed are the repair of
  `excludedBecause` below and three of the storage part's "Differences".
- Every test the list names was counted against its original by its assertions, and those with fewer were read
  side by side.

Repaired:

- `rejudge_campaign` asked `prose_failure` before `stamps_in`; the original asks for the stamps first
  (`replay_w6b_rejudge::asks_for_the_stamps_before_the_prose`).
- A row the plan excludes was written with `excludedBecause` after `status`; the original appends it after
  `gddRevision`, and only the extractor's own exclusion stands after `status` (`check-s.json`, the first text
  of the `life` cases).
- The test of the older database left out the columns and tables gained, the door kept over a later save and
  the verdict stored after the migration. The test that keys
  files by campaign and path did not count the other campaign's files, the one that refuses to change a verdict
  did not count the verdicts, and the one on omitted session fields did not compare the whole session.
- The five `rowsNamedBy` cases of `campaign-scope-report.test.ts` were in no unit's list
  (`tests/w6b_rows_named.rs`).
- This record: line counts, the verdict input's extra fields, and the last "Differences" of the storage part.

After the check: a save writes back text a number column held
(`campaign_storage::text_a_number_column_holds_is_written_back_by_a_save`).

The names left out were searched for again over `src` and `scripts`: as recorded.

## Cases left

- `scope-settle-manager` (41): 40 drive `CampaignManager` and one tests `UNMEASURABLE_PROOF_RE` of
  `campaign-manager.ts` (W9).
- `campaign-scope-report` (17 of 22): they ask `CampaignManager` or the campaign status (W9). No unit's list named
  this file.
- `campaign-status-failed` (3 of 4): they ask `CampaignManager` (W9).
- Nothing has been run on macOS.
- End: Sat Dec 26 09:17:42 UTC 2026
