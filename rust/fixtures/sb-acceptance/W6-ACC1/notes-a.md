# W6-ACC1, writer A: the design document's readers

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
