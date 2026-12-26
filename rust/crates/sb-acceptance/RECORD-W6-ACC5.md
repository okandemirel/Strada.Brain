- Start: Sat Dec 26 10:25:07 UTC 2026

# W6-ACC5: delivery package and campaign status

## Files and lines

| Original, src/campaign | lines |
| --- | ---: |
| delivery-package.ts | 1421 |
| campaign-status.ts | 447 |
| build-status.ts | 103 |
| batch-plan.ts | 101 |
| scene-hygiene.ts | 361 |
| total | 2433 |

| Port, src/campaign | lines | of |
| --- | ---: | --- |
| batch_plan.rs | 139 | batch-plan.ts |
| scene_hygiene.rs | 409 | scene-hygiene.ts |
| build_status.rs | 282 | build-status.ts |
| campaign_status.rs | 16 | campaign-status.ts |
| campaign_status/snapshot.rs | 454 | |
| campaign_status/format.rs | 599 | |
| campaign_status/to_value.rs | 206 | |
| delivery_package.rs | 32 | delivery-package.ts, split as the unit proposes |
| delivery_package/model.rs | 257 | |
| delivery_package/pieces.rs | 996 | |
| delivery_package/verdicts.rs | 137 | |
| delivery_package/gather.rs | 363 | |
| delivery_package/assemble.rs | 118 | |
| delivery_package/render.rs | 214 | |
| delivery_package/store.rs | 402 | |
| total | 4624 | |

Changes to files of other units, all additive: `campaign/mod.rs` (five module lines);
`campaign/campaign_storage.rs` (`repo` is `pub(crate)`); `campaign/campaign_storage/repo.rs`
(`plan_coverage_value` and `independent_review_value` are `pub(crate)`). No lower crate changed.

## Left out

| What | Proof |
| --- | --- |
| `planSessionBatch`'s `budgetMs` and `cap` inputs (batch-plan.ts 38-39) | `grep -rn "planSessionBatch\|budgetMs" src/campaign`: the two callers, in campaign-manager.ts, pass `catalogue`, `played`, `roundSeconds`, `deadlineSeconds` and `bootSeconds` only. `largestDeadlineThatFits` keeps its own `budgetMs`. |

`renderDeliveryPackage` is ported as it is.

## Await points

Of the five files only `buildBuildStatus` is async; every other function is synchronous on both
sides.

| Function | Original | Port |
| --- | --- | --- |
| buildBuildStatus / build_build_status | 1. `await import(...)`, only when measuring a project with no `measurer` passed | 1. `yield_now().await`, on the same condition |
| | 2. `await measurer(root)` | 2. `report.await` on the measurer's task |

## Proof

`fixtures/sb-acceptance/W6-ACC5/`, recorded with Node 26.15.0:

- `cases.json` (`record.ts`) and `heldout.json` (the same recorder, `SB_SEED=90417`, drawn after
  the port was written): 1541 cases each, replayed by `tests/replay_w6e.rs`, collaborator calls and
  their order included. Documents and rendered text are compared as text.
- The store cases run the same operations on a file each, damaged rows included, and compare the
  results, the schema and every row.
- `driver.ts` with `tests/interop_w6e.rs`: the database Node writes is read by the port, the port's
  file and Node's own file after the port had it are read back by Node.
- `ported-tests.txt`: every case of the seven test files; three of `visual-acceptance.test.ts` drive
  `CampaignManager` (W9) and are left.

Not compared: the key order of the scene hygiene report and of the facts the gatherer returns
(neither is serialized anywhere; both sides are sorted). Every part of the facts is compared.

Cases whose result is the system's own (the real file system): the default reader in
`tests/scene_hygiene.rs`, the default measurer in `tests/build_status.rs`, and both in the on-disk
cases of `check_w6e.rs`.

## How the port differs in shape

- `build_campaign_status` takes a `StoredCampaign`: the snapshot passes `compileVerdict` and
  `placeholderArtAtStart` through as stored, and reads the named `scenarios` of a stored
  play-through, which the typed milestone of W6-ACC4 has no field for.
- The delivery package is held as its ordered JSON document, so a stored row reads back as written.

## The independent check

`check-odd.ts` with `check-odd.json` (274 cases of other shapes, the default reader and measurer
included), replayed by `tests/check_w6e.rs`. It found four differences, all for stored data of
other shapes, now repaired: the renderer iterates, measures and throws as the original does for
lists of another type; a piece state that is not a string is looked up by its text; blob columns
of the package database are decoded; a play-through scenario of an unknown name still counts
towards "scenarios not measured".

## Differences that remain

- The typed `PlaythroughEvidence` (W6-ACC4) has no `scenarios`. A milestone loaded with stored
  scenarios and then given a new verdict in memory keeps the stored ones, in the status text and in
  a save, where the original replaces the whole object. **W9 has to close this** with a field in
  the model and codec.
- A milestone or campaign field that is absent or of another type reads as the default the W6-ACC4
  codec gives it, as that record states, before this unit sees it: an unknown `status` reads
  `pending`, a missing `attempts` reads 0, a compile verdict with no `ok` reads as not ok.
- `revision`, `stored_at` and `document_sha256` of a stored package are typed; the original passes
  a value of another type through.
- A lone surrogate inside a nested list in a rendered field becomes U+FFFD.
- A piece state that names a built-in property (`constructor`, `toString`) renders `undefined`.

- End: Sat Dec 26 12:11:21 UTC 2026
