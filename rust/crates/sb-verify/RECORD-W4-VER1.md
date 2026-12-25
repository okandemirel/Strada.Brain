- Start: Fri Dec 25 05:52:52 UTC 2026

# Port record: W4-VER1 (project readers, delivery checks, write judge)

## Files

| Original (`src/agents/`) | lines | Rust (`crates/sb-verify/src/`) |
|---|---|---|
| `autonomy/built-as-specified.ts` | 1972 | `agents/autonomy/built_as_specified/{mod,project_files,unity_yaml,tally,asset_graph,code_scan,refusals,report}.rs`, `media/png.rs` |
| `autonomy/scene-wiring.ts` | 575 | `unity/project_fs.rs`, `unity/rules/{wiring,view_layer,services,bypass}.rs`, facade `agents/autonomy/scene_wiring.rs` |
| `autonomy/project-walk.ts` | 169 | `agents/autonomy/project_walk.rs` |
| `autonomy/asset-provenance.ts` | 157 | `agents/autonomy/asset_provenance.rs` |
| `autonomy/art-direction.ts` | 55 | `agents/autonomy/art_direction.rs` |
| `autonomy/gdd-dimensionality.ts` | 124 | `agents/autonomy/gdd_dimensionality.rs` |
| `autonomy/gdd-media.ts` | 247 | `agents/autonomy/gdd_media.rs` |
| `autonomy/project-inventory.ts` | 139 | `agents/autonomy/project_inventory.rs` |
| `autonomy/project-shell-allowlist.ts` | 434 | `agents/autonomy/project_shell_allowlist.rs` |
| `autonomy/run-design-doc.ts` | 33 | `agents/autonomy/run_design_doc.rs` |
| `autonomy/spec-scope.ts` | 501 | `agents/autonomy/spec_scope.rs` |
| `autonomy/batch-write-gate.ts` | 149 | `agents/autonomy/batch_write_gate.rs` |
| `write-judge.ts` | 439 | `agents/write_judge.rs` |

`re.rs` and `text.rs` are private helpers. No lower crate was changed. `Cargo.lock` gains the crate.

## Left out or folded

- **W4-15, one walker.** `project_walk::stack_walk` serves `TreeSnapshot::replay` and the walkers of
  `built-as-specified.ts` (72-100) and `scene-wiring.ts` (63-89), with links followed; each keeps its
  budget, visit cap and truncation reports. `strada-conformance.ts` is another unit's. `walkCs` of
  `spec-scope.ts` is not part of W4-15 and is ported as it is.
- **W4-26.** The roots list and loop of `findDesignDoc` (`spec-scope.ts` 283, 285-295) are not ported:
  they change no result.
- **W4-34.** `unresolvedPrefabGuids` and `audioClipsBound` are not ported; a search of `src/` finds them
  written in `built-as-specified.ts` and read only by one test case each. With them go the tally's media
  and unresolved guid sets, which fed only those fields. The recording script removes the two keys from
  what it records. `recentFailureRetries` is `completion-review.ts`, another unit's.
- **`media::audio`** has no function of its own in the original, so the module is not created.

## Differences of form

- `isChainDispatchTool` is the `Option` a tool's trait gives of `ChainDispatchTool`.
- `withRunDesignDoc` is `with_run_design_doc` over the `sb_rt` ambient value; it takes a future, as its
  one caller (`background-executor.ts`) passes an async function.
- `realTarget` recurses in the original; here a loop climbs and then descends with one await a level.
- `sb_rt` has no file I/O of its own. In the asynchronous measurement alone, each `fs/promises` call
  does its work at the call and then takes one turn of the loop (`project_walk::io`), so timers and
  other chains are served during the walk, as the original's test "serves the event loop while it walks
  and reads" asks. Elsewhere (the judge) such a call is ready at once, as in the other ported crates.
- A `return x || promise` in an async function (`isKept`) is one `start(...).await`.

## Await points (original / Rust)

| async function | original | Rust |
|---|---|---|
| `isProceduralMeshFileAsync` | open, read, close | the same three |
| `assessBuiltAsSpecifiedAsync` | access, `snapshotTree`, `forEachFileText`, mesh check per `.obj`, `readFile` per image and clip | the same five |
| `readEntries` | `readdir`, `stat` per link | the same two |
| `snapshotTree` | `readEntries` per directory | the same one |
| `forEachFileText` | `readFile` per file in a worker, `Promise.all` | the same two |
| `realTarget` | `realpath`, itself for the parent | `realpath`, the level below |
| `namesAFile` | `stat` | `stat` |
| `contentHash` | `readFile` | `readFile` |
| `gitKeeps` and its `git` | `runProcess`; two `git` calls, the second only after a non-empty first | the same |
| `targetOf` | `realTarget` | `real_target` |
| `isKept` | `contentHash` (only when the task owns the path), returned `gitKeeps` | `content_hash`, `git_keeps` |
| `touch` | `targetOf`, `stat`, `isKept` | the same three |
| `remove` | `touch`, `targetOf`, `stat`, `isKept` | the same four |
| `judgeWrite` | `realTarget` twice, then per operation `remove`, `touch`, `targetOf`, `stat`, `namesAFile` as each branch has them | the same, in the same order |
| `ownedContent` | `contentHash` per owned file | the same one |

## Proof

- `fixtures/sb-verify/W4-VER1/record.ts` records the original (Node 26.15.0) at its public surface into
  `cases.json`; `tests/replay.rs` replays it. Worlds record the order of the injected reader's calls.
- macOS: the original recorded there with both seeds answers differently in 9 world cases: a
  design document is found under another letter case. They are in `cases.macos.json` and
  `heldout.macos.json`. (Its zlib also packs the recorder's own pictures differently: inputs.)
- Held-out: `heldout.json`, the same script under `SB_SEED=730041`, recorded after the port matched and
  replayed by the same test; all equal. Another seed replays with `SB_HELD_OUT`. The checker's own
  scripts were scratch work and are not kept; what they found is under "Independent check".
- `fixtures/sb-verify/W4-VER1/ported-tests.txt` lists every case of the original's test files. Left: five
  cases of `write-judge.test.ts` that call only `chat-work-store.ts` or `task-storage.ts` (W4-REC2).
  In `asset-provenance.test.ts` the files the two generators (another unit) would write are built by the
  test itself, so the one assertion on a generator's own answer (its helper's `isError` is false) has no
  counterpart; every assertion on this unit's code is kept.
  Two cases that read a left-out field (W4-34) now assert the live count it was made from.
- The worlds hold symbolic links, and the judge worlds run the system's `git` behind a stand-in on PATH
  that writes down each call's folder and arguments, so the order of git calls is compared; none of git's
  own text reaches a result.
- Windows only, not run here: `text::real_path` strips the `\\?\` prefix of `canonicalize`; its test is
  `cfg(windows)`.

## Independent check

Held-out inputs of the checker's own replayed equal after three repairs, each with a test that fails
without it: a script name after `:::` (`tally.rs`), the key order of `owned_content`
(`write_judge.rs`), and file times 100 ns apart (`media/png.rs`). The report's `to_json`, which only the
replay read, moved to `tests/replay.rs`, and `run_design_doc_scope`, which nothing needs, is gone.

## Not done

- Windows: nothing was run there. `write_judge.rs` and `text.rs` use POSIX path rules, and the judge has
  no file identity outside Unix.
- macOS: nothing was run there.

## Gates

Linux, Node 26.15.0, after merging `origin/feat/rust-port`: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass.

- End: Fri Dec 25 07:46:59 UTC 2026
