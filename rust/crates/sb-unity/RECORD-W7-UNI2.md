# Port record: W7-UNI2 (local models and sprite generation)

- Start: Fri Dec 25 17:06:59 UTC 2026

## Files

| original (lines) | port |
|---|---|
| `src/assets-local/local-model-runner.ts` (1345) | `assets_local/local_model_runner/`: `mod`, `drivers`, `layout`, `hf_cache`, `pinning`, `process_tree`, `env`, `installer`, `background_removal`, `queue`, `validate`; the four Python texts are `*.py` beside them, taken from the original's exports |
| `src/assets-local/model-catalog.ts` (224) | `assets_local/model_catalog.rs` |
| `src/assets-local/weights-lock.ts` (136) | `assets_local/weights_lock.rs` |
| `src/core/assets-local-setup.ts` (100) | `core/assets_local_setup.rs` |
| `src/agents/tools/unity/sprite-generate.ts` (1365) | `agents/tools/unity/sprite_generate/`: `png`, `raster`, `meta`, `target`, `prompt`, `provider`, `draw_pipeline`, `tool` |
| `src/agents/tools/unity/png-chunk.ts` (30) | `agents/tools/unity/png_chunk.rs` |
| `src/agents/tools/unity/procedural-overwrite.ts` (57) | `agents/tools/unity/procedural_overwrite.rs` |
| `src/agents/tools/unity/generated-asset-guard.ts` (331) | `agents/tools/unity/generated_asset_guard.rs` |

Also new: `agents/tools/unity/deflate.rs`, `fsx.rs` (the file calls, with Node's error texts),
`assets_local/machine.rs` (environment, platform, memory, `Math.random`).

`deflate.rs`: Node 26.15.0 links Chromium's zlib, whose level-9 stream differs from stock zlib,
zlib-rs and miniz_oxide, so no crate gives the same PNG bytes. The port is its own level-9
deflate, matched against Node on 200 random buffers and by every recorded PNG.

Since unit F2-SLIM `deflate.rs` is gone and `flate2` writes the PNG data (RECORD-F2-SLIM.md).

## Left out

- `localAssetsRoot` (local-model-runner.ts 1307-1309). Proof: `grep -rnw localAssetsRoot src scripts`
  finds the definition only.

## Lower crates

No change.

## Seams

- `LocalModelRunner::new(spawn)`, `spawn_on(host)`, `GeneratorOptions`: the original's own seams.
- `SetupWorld` hands the command its device, runner and console; the original takes them from
  its imports.
- `test-hooks` only: `assets_local::test_hooks::{set_env, set_random}`, `LocalModelRunner::stand_in`
  and `write_scripts_now`.

## Awaits

| function | original | port |
|---|---|---|
| `install` | python venv, pip upgrade, `return await installFromRepo`, pip install, `fetchWeights` | the same five, in order (`installer::installing`) |
| `installFromRepo` | rev-parse, `checkoutPinnedRepo`, clone, torch probe, torch install, requirements, `fetchWeights` | the same seven |
| `checkoutPinnedRepo` | each of three git steps, rev-parse | the same two sites |
| `fetchWeights` | spawn | spawn |
| `textToImage` | `preflight`, `inference` | `take_turn(PREFLIGHT)`, `take_turn(INFERENCE)` |
| `textToImageBatch` | `preflight`, `inference` | the same two |
| `imageToMesh` | `inference` | `take_turn(INFERENCE)` |
| `ensureBackgroundRemoval` | probe, pip install, probe | the same three |
| `runAssetsLocalSetup` | `rl.question`, `runner.install` | `question`, `install` |
| `execute` | the `executeBatch` return, the draw closure | the same two |
| its draw closure | `executeLocal`, `validatePath`, `executeProcedural` twice | the same four |
| `executeLocal` | two imports, `validatePath`, `defaultPrompt`, `defaultNegative`, `textToImage`, retry | two `yield_now`, then the same five |
| `executeBatch` | `this.execute` per item; two imports, `defaultNegative`, `validatePath` and `defaultPrompt` per job, batch or single draw, batch or single retry | the same, imports as `yield_now` |
| `executeProcedural` | import, `validatePath` | `yield_now`, `check_path` |
| `defaultPrompt`, `defaultNegative` | import | `yield_now` |

`take_turn` waits as `inference` and `preflight` do: the next queued spawn starts before the
caller of the last one resumes (`runner_inference::the_next_inference_starts_before_the_caller_hears_of_the_last`).

## Behaviour that rests on the machine

- Several tool calls at once: where the original's own order varies between recordings (48 of 200
  held-out cases, five recordings each), it is the disk's.
- `tests/sprite_folder_case.rs` (Linux only): `assets/lower` against a project that holds `Assets/`.
  On a file system that folds case the original answers otherwise.
- `tests/runner_process.rs` runs a real `sh` and asks `ps` for a state letter.
- Two tests in `src/fsx.rs` run on Linux only (`/proc`, `/dev/full`).
- The default console's `question` reads standard input on the loop thread (nothing else runs
  during `assets-local-setup`). A closed input leaves the question unanswered, as `readline` does.

## Open: the order between tool calls that overlap

In 28 of the other 152 cases the port draws in another order than the original, which is stable
there. Each call alone matches. The cause is `sb_security`'s `validate_path`: its disk calls are
ready at once, where Node comes back from each in a later turn of the loop. The microtasks an
`await import` takes do not matter: 1, 6 (plain Node) and 7 (under `tsx`) all leave 28. With two
turns of the loop before `validate_path`, and a third for a target that is missing, none is left.
That belongs in `validate_path` itself, so it is not imitated here.

## Proof

- `rust/fixtures/sb-unity/W7-UNI2/`: `record.ts`, `cases.json` (seed 8282), `heldout.json`
  (seed 90417, recorded after the port matched), replayed by `tests/replay_w7_uni2.rs`.
  Recorded with Node 26.15.0. The procedural PNG and `.meta` bytes are compared whole; a GUID the
  call itself drew is masked.
- Real generation is not proved: no Apple Silicon GPU, weights or Unity editor here. Every
  subprocess is stood in.

## Not done

- macOS: nothing was run there.
- Real generation (below) and the order of overlapping calls (above).

## Gates

On the final code, Linux: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --
-D warnings`; `cargo test --workspace` (6592 passed, 4 ignored);
`npx vitest run src/tests/provider-key-literals.test.ts`. `origin/feat/rust-port` held nothing
this branch lacked.

- End: Fri Dec 25 18:55:18 UTC 2026
