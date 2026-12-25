# W6-ACC1, writer C: producer evidence, how-to-run and the small campaign files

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
