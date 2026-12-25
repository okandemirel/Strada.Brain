# W7-UNI3 port record: mesh, audio, prerender, asset store and scene tools

- Start: Fri Dec 25 20:52:57 UTC 2026

## Files

Original paths are under `src/agents/tools/unity/`, Rust paths under
`rust/crates/sb-unity/src/agents/tools/unity/`. Line counts include doc comments.

| Original (lines) | Rust |
|---|---|
| `mesh-generate.ts` (1013) | `mesh_generate/`: `geometry`, `primitives`, `organic`, `obj`, `local_lift`, `tool`; `mesh.description.txt`, `mesh.schema.json`, `model.meta.txt` |
| `prerender-frames.ts` (547) | `prerender_frames/`: `script`, `tool`; `render.cs.txt` and the tool texts |
| `audio-generate.ts` (410) | `audio_generate.rs`, `texts/audio.*` |
| `unity-cli-path.ts` (30) | `unity_cli_path.rs` |
| `asset-store-cloud.ts` (477) | `asset_store_cloud.rs` |
| `my-assets-cloud-tool.ts` (213) | `my_assets_cloud_tool.rs` |
| `unity-link-runner.ts` (556) | `unity_link_runner.rs`, `texts/consent_script.cs.txt` |
| `scene-binding.ts` (574) | `unity_yaml/`: `document`, `sprite_meta`; `scene_binding/`: `ops`, `tools` |
| `delivery-measure.ts` (74) | `delivery_measure.rs`, `texts/delivery_measure.*` |

Shared by these: `tool_input.rs` (input reading, path check) and `js_math.rs` (V8's `sin`/`cos`, which
the system's math library does not give bit for bit). `unity_yaml::Said` carries the two scene errors that
quote a caller's text.

The type-only union `MeshShape` has no Rust type: a shape is a string checked against `MESH_SHAPES`.

## Changes outside the unit's files

- `sb-unity/Cargo.toml`: dependency on `sb-net` (the asset store client's fetch).
- `assets_local/machine.rs`: `homedir` and `strada_home_entry`, crate visible.
- `fsx.rs`: `write_mode` and `chmod`.
- Unit W7-UNI2's `sprite_generate`: `tool`, `strip_trailing_slashes`, `is_sprite_name`,
  `OBJECT_PROTOTYPE_KEYS`, `starts_under_assets` and the `tool` helpers became crate visible, and
  `executeProcedural`'s target path check now calls the shared `target_path`.
- Lower crates: no source change. `sb-workspace/tests/tree_change_index_tripwire.rs` gained the
  original's `UNROUTED` entry for `refresh_access_token` (and its stale-entry check): the lock it
  takes is on the folder of the account link file, outside every project.

## Left out or folded

- W7-28a, joining rings into faces: one function, `primitives::join_rings`. Proof:
  `diff <(sed -n 148,156p mesh-generate.ts) <(sed -n 260,268p mesh-generate.ts)` differs only in the
  ring count's name (`rng`, `totalRings`).
- W7-28b, the target path check: one function, `tool_input::target_path`, called by both tools. Proof:
  `diff` of mesh-generate.ts 963-969 and sprite-generate.ts 1298-1304 differs only in `.obj`, `.png`.

## Await points

`import` is a dynamic import (`yield_now`). Each row is in order; a method of the original that awaits
nothing is not listed.

| Function | Original | Rust |
|---|---|---|
| `MeshGenerateTool.execute` | `executeLocal`; `this.execute` (fallback); `validatePath` | `start(execute_local)`; `start(run)`; `target_path` inside `procedural` |
| `executeLocal` | 4 imports; `validatePath` (given image) or the concept step: (`validatePath`), async closure (import), `textToImage`; `validatePath`; `imageToMesh` | 4 `yield_now`; `validate` or: `start(concept_prompt)` (`yield_now`), `text_to_image`; `target_path`; `image_to_mesh` |
| `PrerenderFramesTool.execute` | `validatePath`; `validatePath`; import; `validatePath`; 2 s timer per poll | `validate`; `validate`; `yield_now`; `validate`; `sleep(2000)` per poll (`render`, awaited directly) |
| `AudioGenerateTool.execute` | `validatePath` | `target_path` |
| `searchStore` | fetch; `json` | `send`; `json_of` |
| `listPurchases` | `getToken`; fetch; `json` | `token_call`; `send`; `json_of` |
| `getDownloadInfo` | `getToken`; fetch; `json` | `token_call`; `send`; `json_of` |
| `downloadPackage` | `getDownloadInfo`; `getToken` (packages host only); fetch; `arrayBuffer`; import | `start(get_download_info)`; `token_call`; `send`; `array_buffer`; `yield_now` |
| `getToken` | returns the refresh in flight (`.finally` adds ticks) | `token` awaits the one shared task, which settles on the original's tick |
| `refreshAccessToken` | lock (syncing only); fetch; `json` | lock task (syncing only); `send`; `json_of` (`refresh_locked`, awaited directly) |
| `MyAssetsCloudTool.execute` | one of `searchStore`, `listPurchases`, `downloadPackage`, `getDownloadInfo` | the same, each `start(..).await` |
| `exchangeCode` | fetch; `text` (failure only); `json` | `fetch`; `text`; `text` then parse |
| `defaultWaitForOutput` | 2 s timer per poll | `sleep(2000)` |
| `runUnityLink` | launch promise; wait; 400 ms timer per read retry; `exchangeCode` | `launch` task; `wait` or `start(default_wait_for_output)`; `sleep(400)`; `start(exchange_code)` |
| `checked` (scene binding) | `validatePath` | `validate` |
| `BindSpriteTool.execute` | `checked`; `checked` | `start(checked)` twice |
| `PlacePrefabTool.execute` | `checked`; `checked` | `start(checked)` twice |
| `UnityDeliveryMeasureTool.execute` | none | none |

## Proof

- Recorded from the original with Node 26.15.0: `rust/fixtures/sb-unity/W7-UNI3/record.ts` to
  `cases.json` (431 cases: results, error text, collaborator calls in order, and the files left
  behind; generated files and scene edits byte equal through their hashes).
- `heldout.json`: 431 cases of another seed, recorded after the port matched.
- `tests/replay_w7_uni3.rs` replays both. Its guids, file ids, temporary folders and dates are masked on
  both sides.
- `rust/fixtures/sb-unity/W7-UNI3/ported-tests.txt`: 123 of the 144 cases of the eleven test files have
  a Rust counterpart; 21 of `goals/decomposer-game-rules.test.ts` are left (W6-GOAL, and one that reads
  `bootstrap.ts`). Source-text cases check the Rust source instead.

## Gates

On Linux, after merging `feat/rust-port`: `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -- -D warnings` and `cargo test --workspace` (8214 passed, 0 failed) pass, as does
`npx vitest run src/tests/provider-key-literals.test.ts`. They ran with `CARGO_INCREMENTAL=0` and no
debug information, to fit the machine's disk.

## Check

An independent check replayed about 12,000 inputs of its own against the original and found four
differences, all repaired with a test each: half a surrogate pair in three scene and prerender answers,
the tick a shared token refresh settles on, the `keys` logged for a token reply that is no object, and
(afterwards) half a surrogate pair in three error messages.

## Not done

Half a surrogate pair still becomes U+FFFD where a shared type is a `String`: JSON syntax errors
(`AppError`), paths given to the model runner, the `Authorization` header, and style colours handed
straight to the resolver (the `style.json` schema rejects such a colour).


Real runs wait: no Unity editor, Unity account or local models here. The editor, the Unity CLI, the
identity and package servers and the model runner are stood in.

Not exercised: macOS, and two processes refreshing the account token at once. Compared by reading
only: the await ticks of the tools that check paths (their file reads are real) and the 30-minute
prerender timeout.

## macOS

`tests/unity_prerender.rs` and `tests/unity_generator_auto.rs` run a `#!/bin/sh` stand-in or are unix
only. No expected result here is text of the system's own tools.

- End: Fri Dec 25 23:32:47 UTC 2026
