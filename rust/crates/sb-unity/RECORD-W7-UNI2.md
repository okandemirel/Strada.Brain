# Port record: W7-UNI2 (local models and sprite generation)

- Start: Fri Dec 25 ~17:07 UTC 2026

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

- Several tool calls at once: a dynamic import takes Node several microtasks and the port one,
  and `validatePath` then waits on the disk, so the order between the calls is not reproduced.
  Each call alone is.

- `tests/sprite_folder_case.rs` (Linux only): `assets/lower` against a project that holds `Assets/`.
  On a file system that folds case the original answers otherwise.
- The default console's `question` reads standard input on the loop thread (nothing else runs
  during `assets-local-setup`). A closed input leaves the question unanswered, as `readline` does.

## Proof

- `rust/fixtures/sb-unity/W7-UNI2/`: `record.ts`, `cases.json` (seed 8282), `heldout.json`
  (seed 90417, recorded after the port matched), replayed by `tests/replay_w7_uni2.rs`.
  Recorded with Node 26.15.0. The procedural PNG and `.meta` bytes are compared whole; a GUID the
  call itself drew is masked.
- Real generation is not proved: no Apple Silicon GPU, weights or Unity editor here. Every
  subprocess is stood in.
