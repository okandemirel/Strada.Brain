- Start: Fri Dec 25 07:52:06 UTC 2026

# W5-LRN1: learning storage

## Files

| Original | Lines | Port (`rust/crates/sb-learning/src`) |
|---|---|---|
| `src/learning/storage/learning-storage.ts` | 4089 | `learning/storage/learning_storage/`: `mod.rs` (connection, prepared statements, errors), `schema.rs`, `sql.rs` (the SQL texts, byte for byte), `batch_writer.rs`, `ownership.rs`, `read_models.rs`, `rows.rs`, `repo/{instinct,scope,experience,error_knowledge,evolution,ledger,feedback}.rs`; `learning/storage/json_records.rs` (the JSON columns) |
| `src/learning/storage/migrations/index.ts` | 148 | `learning/storage/migrations/mod.rs` |
| `src/learning/storage/migrations/001-cross-session-provenance.ts` | 54 | `learning/storage/migrations/001_cross_session_provenance.rs`, module `cross_session_provenance_001` (a name cannot start with a digit) |
| `src/learning/project-scope.ts` | 62 | `learning/project_scope.rs` |

`LearningStorage` implements `sb_contracts::traits::TrajectoryStore`. No lower crate was
changed; `Cargo.lock` gains the new crate.

## Await points

None of the four originals has an `async` function, an `await` or a promise, and the port has
none: every method is a plain `fn` whose database work is a blocking `sb-sqlite` call (not a
yield point). The two `TrajectoryStore` methods are not `async` either. The one timer
(`startBatchFlushTimer`, 5000 ms) is `sb_rt::set_interval`; what its callback throws goes to
`sb_rt::uncaught`.

| Original async function | Awaits there | Awaits here |
|---|---|---|
| (none) | 0 | 0 |

## Left out

| What | Proof (searched on this branch, tests aside) |
|---|---|
| W5-10: `deleteInstinct`, `createTrajectoryImmediate`, `getErrorPatterns`, `searchErrorPatterns`, `createSolution`, `updateSolutionStats`, `recordObservationImmediate`, `getEvolutionProposals`, `debugClearRuntimeArtifactOwnership`, `getInstinctsByScope`, their row types and statements; the `solutions` table, its index, `error_patterns_fts` and its triggers | none of the names is used outside `learning-storage.ts`, except `getErrorPatterns` at `learning/matching/pattern-matcher.ts:618` (W5-12) |
| W5-15: `createEvolutionProposal`, the `evolution_proposals` table and its two migrations | the only `SELECT` was `getEvolutionProposals`; the other caller is `runtime-artifact-manager.ts` (W5-LRN2) |
| W5-X1: `migrateStatusConstraint`, `migrateTypeConstraint` | `instincts RENAME TO` is in these two and `migrateTypeConstraintV2` only; confirmed by replay, below |
| W5-25: the bound values and the reads of the five factor columns, `updateInstinctFactor` | outside storage they are read by `confidence-scorer.ts:103-107` (`calculate`, W5-11) only. The columns stay in the schema: the table rebuild names them and the original's new database has them; their defaults equal what the original's insert wrote |

W5-X4: `createInstinct` and `updateInstinct` share `head_values`/`tail_values`; the insert adds
`id`, `embedding`, `created_at`, the update sets `updated_at` to now.

An old database keeps the left-out tables it has; the port neither reads nor changes them.

### W5-X1: what the fold changes on an old database

Replayed on databases of every generation, each started three times. After the second start
schema and rows are equal to the original's. After the first start alone:

- A database from before `permanent` or `tool_chain`: the original has the two `idx_instincts_*`
  indexes, the port gets them at the next start (the last rebuild finds the names still on the
  old table, which it then drops; the original does the same to a database that needs only that
  rebuild).
- A database from before `tool_chain` with a NULL `bayesian_alpha`/`beta` and applications: the
  original's earlier rebuild writes 1 and the same start derives the pair from the stats; the
  port writes 1 after the derivation, which the next start then does.

## Where the types hold less than the original

The contracts type the JSON columns. A column that only another writer could have made this way
reads differently, and an update would write it back differently: a non-array where a list is
declared reads as empty; a number or boolean in a list of strings reads as its text; a non-number
in `embedding` reads as NaN. Objects keep every member they were read with (`json_records.rs`).

`incrementWeeklyCounter` takes an enum, so a name the table's `CHECK` would refuse cannot be
passed. `messageRef` left out is `None`; there is no `null`.

## Proof

- `tests/replay.rs`: 339 recorded cases from the original (calls and their values, error names
  and texts, warnings, schema and row dumps), in
  `rust/fixtures/sb-learning/W5-LRN1/scenarios.json`, with the databases Node wrote in
  `scenarios-db/`: five old generations, an empty file, and one written by the original.
  Recorded with Node 26.15.0.
- Held out, after the port was written: `SB_SEED` 7, 991122 and 31337 (360 cases each), replayed
  with `SB_FIXTURE`; all equal.
- The test files' cases by name: `rust/fixtures/sb-learning/W5-LRN1/ported-tests.txt`.
- Not compared: the order of the SQL statements inside a call (what they leave and return is),
  and the objects of the left-out tables.
- `does_not_leak_the_replaced_connection_when_initialize_is_called_twice` counts descriptors
  through `/proc/self/fd`, as the original's helper does; without it both count 0.

