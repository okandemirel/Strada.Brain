# W6-ACC1 port record: design-document claims and requirements

- Start: Fri Dec 25 11:12:11 UTC 2026

The port was written by three writers; their sections follow. No file of the unit has an `async`
function, a `Promise` or a `.then`, so there is no await point on either side and no use of `sb-rt`.
The `comparator` module of the proposed split does not exist: no function belonged in it.
No file of the unit throws an error of its own except `producer-failure.ts`; a pattern that runs
out of stack comes back as `sb_js::JsError`.

Lower crates: no change.

"Verdict and gate corpora" is read as the recorded cases of the functions that judge and refuse
(claim assessment, comparison and platform readers, evidence admission, requirement
reconciliation), replayed from the fixtures below.

## W6-ACC1, writer A: the design document's readers

| original (lines) | port (under `rust/crates/sb-acceptance/src/campaign/`) |
|---|---|
| `level-count.ts` (50) | `level_count.rs` |
| `comparison-reader.ts` (178) | `comparison_reader.rs` |
| `gdd-platform.ts` (489) | `gdd_platform.rs` |
| `gdd-claims.ts` (1160) | `gdd_claims/{mod,clause,run_hints,sessions,report}.rs`, `gdd_claims/extract/{numeric,budgets}.rs`, `gdd_claims/assess/numeric.rs` |
| `gdd-scope.ts` (313) | `gdd_scope.rs` |
| `types.ts`, `PlaythroughEvidence` and its field types | `types.rs` (declarations only) |

Split of `gdd-claims.ts`: no function is left for a `comparator` module, so there is none; the
small helper `unit` is in `report.rs`, its only caller. The split adds no await.

Left out: nothing.

Async functions: none in these files.

Lower-crate additions: none. In this crate, `re.rs` gained the UTF-16 forms of its calls
(`test_u`, `exec_u`, `all_u`, `replace_u`, `split_u`).

Recorded cases: `record-a.ts` writes `cases-a.json` (seed 6101) and `heldout-a.json`
(`SB_SEED=918273`); `tests/replay_a.rs` replays both.

Where the shape differs, with the same behaviour:

- A function that runs a pattern returns `Result<_, JsError>`, for the error V8 throws when a
  match runs out of stack.
- The exported patterns (`MINOR_UNIT_RE`, `TRIVIAL_HEADING_RE`, `WORK_DEMAND_RE`,
  `DURATION_LABEL_RE`) are functions that test a text.
- `host_target_of` takes Node's platform names; `host_target` maps the Rust OS name to them.
- An absent field of a record is `None`. A field of the wrong type in a producer's record
  (the `identityVerified: "false"` and `null` rows of `gdd-claims.test.ts`) has no other form
  in `PlaythroughSession`, so the Rust test states those rows as `None`.
- `game_level_count` returns `Option`: empty only for an empty list, where the original's
  `reduce` would throw. Its one caller passes at least two counts.

## Writer B: campaign/requirement-identity.ts

### Files and lines
- `src/campaign/requirement-identity.ts` (724 lines) -> `campaign/requirement_identity.rs` (re-exports) and
  `campaign/requirement/{normalize,fingerprint,codec,reconcile}.rs` (731 lines).
- Tests: `tests/requirement_identity.rs` (22), `tests/requirement_identity_closure.rs` (8), `tests/replay_b.rs`.
- Fixtures: `record-b.ts`, `cases-b.json` (2159), `heldout-b.json` (2140), `ported-tests.txt`. Node 26.15.0.

### Left out
- `isCosmeticRewording` (lines 350-368). `grep -rnw isCosmeticRewording src scripts`: only its definition and
  comments in requirement-identity.ts, and the two test files. Its rule cases assert `content_fingerprint`.
- `reconcileDeferred` is a field of `types.ts`, not of this file. A requirement tail with keys this codec does
  not know reads as before.
- Cases about `requirementKey`, the planner and the manager: listed in `ported-tests.txt`. No trait mock is used,
  since each asserts that later code's own behaviour. `directive-no-audit.test.ts` (all 4) reads
  campaign-manager.ts, which has no Rust counterpart on the base.

### Async
None in the original file, none in the port: no await points.

### As the original has it, and differences of shape
- `stemWord` looks words up in a plain object, so `constructor` (and, called directly, the other inherited
  members) answers with a function; the port answers with that function's text, which is what the fingerprint
  joins and hashes.
- `/[^s]s$/u` does not match behind an astral character in V8; the port matches that (found by held-out cases).
- Requirement texts are `&str`: nothing in this file cuts inside a surrogate pair. A lone surrogate cannot be
  passed in.
- Regex failures (backtracking) come back as `Result<_, JsError>`.
- `ReconcileInput.previous` / `proven` default to empty instead of being optional; `identifyRequirements`
  returns the struct `Identified`.

### Lower crates
No additions. `src/re.rs` is unchanged.

## W6-ACC1, writer C: producer evidence, how-to-run and the small campaign files

| original (lines) | port (under `rust/crates/sb-acceptance/src/campaign/`) |
|---|---|
| `producer-evidence.ts` (722) | `producer_evidence.rs` (re-exports), `evidence/{types,parse,admit,session_plan}.rs` |
| `producer-failure.ts` (38) | `producer_failure.rs` |
| `file-freshness.ts` (25) | `file_freshness.rs` |
| `project-repository.ts` (37) | `project_repository.rs` |
| `how-to-run.ts` (272) | `how_to_run.rs` |
| `artifact-run-command.ts` (19) | `artifact_run_command.rs` |

Left out: nothing. `MAX_SESSIONS_PER_RUN` comes from `sb-values`.

Async functions: none in these six files, so no await points on either side.

Lower-crate additions: none. New dependencies of this crate: `sb-log` (Node's file error
text), `thiserror` (`ProducerFailure`).

Where the shape differs, with the same behaviour:

- `crypto.randomUUID` (`issue_run_id`), the reader of `readUnityVersion` (`read_file_utf8` in
  the product) and `process.env` of `certainlyNoRepository` are passed in.
- The strings of a ticket are `String`: the coordinator makes them. The strings a producer
  sends stay `JsString`, lone surrogates included, and so does a refusal's `detail`.
- `receiptOfFailure(err)` takes the thrown value's `receipt` property, where it has one.
- `extractCoreLoop` returns `JsString` (a cut can split a surrogate pair). `HowToRunFacts`
  holds `String`: the page is only written to a file, where Node writes U+FFFD too.
- The `how-to-run` case that measures with `scene-hygiene.ts` (W6-ACC5) has that module's
  three results written out as facts.

Recorded: `record-c.ts` to `cases-c.json`, and `heldout-c.json` with `SB_SEED=90417`, replayed
by `tests/replay_c.rs`. The `disk-*` and `git-*` cases build their worlds with symbolic links
and need no `.git` above the temporary folder.
