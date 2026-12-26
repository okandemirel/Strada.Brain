## Writer A: evidence ledger, artifact digest and layout, project identity, negative controls, worst performance

### Files

| Original (lines) | Port (lines) |
|---|---|
| `campaign/evidence-ledger.ts` (635) | `campaign/evidence_ledger.rs` (13, the facade), `evidence/ledger.rs` (340), `artifact/layout.rs` (251), `artifact/digest.rs` (381), `artifact/digest/coarse_clock_tests.rs` (180, tests) |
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

| Original | Port (`artifact/digest.rs`) |
|---|---|
| `artifactDigestAsync`: `await artifactFilesAsync`, then `for await` over the chunks of each file | `digest_of_async`: `artifact_files_async(..).await`, then one turn a chunk and one for the end of each file |
| `artifactFilesAsync`: `await stat` a listed file; `await walk` the root; `await stat` the artifact; `await readdir` beside it; `await walk` a companion | `artifact_files_async`: the same five, in that order |
| `walk`: `await stat`; `await readdir`; `await walk` each entry | `walk_async`: the same three |

`artifact_digest_async` only turns the error of `digest_of_async` into no answer, as the original's `catch`
does.

### Recorded and replayed

`rust/fixtures/sb-acceptance/W6-ACC4/record-a.ts` (Node 26.15.0), 1260 cases: identity reading and judging,
worst performance, artifact digests, manifests and layout roots over worlds built on disk, negative controls
with the reads they make, and ledger sessions. `cases-a.json` and `heldout-a.json` (`SB_SEED=911`, recorded
after the port was written) are replayed by `tests/replay_w6a.rs`; further seeds 5 and 77777 also matched
(`SB_HELD_OUT_A`). The evidence database is written by each side and read and written on by the other
(`driver-a.ts`, same test file).

### Differences

- The artifact walk recurses over the folders of the disk with no depth guard; the system's path length
  bounds it.
- A name on disk or in a manifest that is not UTF-8 is read lossily.
- A ledger row's `state` is kept as the text in the column.

### Tests of the original

Listed by name in `rust/fixtures/sb-acceptance/W6-ACC4/ported-tests-a.txt`.
