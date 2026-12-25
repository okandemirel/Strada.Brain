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
| W5-25: the bound values and the reads of the five factor columns, `updateInstinctFactor` | outside storage they are read by `confidence-scorer.ts:103-107` (`calculate`, W5-11); their users in `instinct-retriever.ts` and `feedback-handler.ts` are W5-LRN2. The columns stay in the schema: the table rebuild names them and the original's new database has them; their defaults equal what the original's insert wrote |

W5-X4: `createInstinct` and `updateInstinct` share `head_values`/`tail_values`; the insert adds
`id`, `embedding`, `created_at`, the update sets `updated_at` to now.

An old database keeps the left-out tables it has; the port neither reads nor changes them.

### W5-X1: neither rebuild folds, both are ported

Databases of every generation were replayed, each started several times with an outcome written
between two starts. The V2 rebuild neither derives alpha and beta from the stats nor creates the
`idx_instincts_*` indexes in the same start, so the two older ones show:

- without `migrateTypeConstraint`, on the old generations;
- without `migrateStatusConstraint`, on a table that has `tool_chain` and not `permanent`, and
  on any database that still holds the row `__check_permanent__`: the original writes and
  removes that row in two statements, and its next start then rebuilds the table, which sets
  `trust_level` and `seed` back or fails on a type or status of today.

The two have the same table and the same copy, so the port calls one function with two probes.

## Where the types hold less than the original

The contracts type the JSON columns. A column that only another writer could have made this way
reads differently, and an update would write it back differently: a non-array where a list is
declared reads as empty; a number or boolean in a list of strings reads as its text; a non-number
in `embedding` reads as NaN. Objects keep every member they were read with (`json_records.rs`).

`incrementWeeklyCounter` takes an enum, so a name the table's `CHECK` would refuse cannot be
passed. `messageRef` left out is `None`; there is no `null`.

## Proof

- `tests/replay.rs`: the cases recorded from the original (calls and their values, error names
  and texts, warnings, schema and row dumps), `scenarios.json` (341) in
  `rust/fixtures/sb-learning/W5-LRN1/`, with the databases Node wrote in `scenarios-db/`: five
  old generations, an empty file, and one written by the original. Recorded with Node 26.15.0.
- Held out, after the port was written: `heldout.json` (362, `SB_SEED=991122`) with
  `heldout-db/`, replayed by the same test.
- `edges.json` (54, from `record-edges.ts`), replayed by the same test: where the database is
  opened, the maintenance lock, tables that lack a column (which statements stay usable), other
  pairs of old CHECKs, probe rows that were left, odd stored values, limits, ties, batches that fail,
  and random sequences of calls. `SB_SEED` draws other sequences.
- `tests/flush_timer_test.rs`: the 5000 ms writer under virtual time, and its failed write.
  `tests/old_tables_test.rs`: a left-out table keeps its rows.
- The test files' cases by name: `rust/fixtures/sb-learning/W5-LRN1/ported-tests.txt`.
- Not compared: the order of the SQL statements inside a call (what they leave and return is),
  and the objects of the left-out tables in the replayed dumps.
- `does_not_leak_the_replaced_connection_when_initialize_is_called_twice` counts descriptors
  through `/proc/self/fd`, as the original's helper does; without it both count 0.

## Checked

On the tree with `origin/feat/rust-port` merged (Linux, Node 26.15.0): `cargo fmt --all --check`
and `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace`
2991 passed, 0 failed, 4 ignored. Further seeds of `record.ts` (5150, 80808) and of
`record-edges.ts` (4242, 777001) replay equal. Not run on macOS. The constructor's default paths
(`new`, with `STRADA_HOME`) were compared by reading only.
- End: Fri Dec 25 09:13:45 UTC 2026
