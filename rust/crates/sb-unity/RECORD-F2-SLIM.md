# F2-SLIM: surplus code the port brought in

- Start: Sat Dec 26 07:27:56 UTC 2026

Base: `feat/rust-port` at ad649313. Node 26.15.0, `npm ci`.

## Items

| item | on the base | what was changed | guarded by |
| --- | --- | --- | --- |
| 1 `deflate.rs` | open | removed; `flate2` level 9 writes the PNG data | `replay_w7_uni2.rs` (`picture`), `compresses_a_picture_about_as_well_as_node_does` |
| 2 one function each | open | `sb_log::node_fs::copy_file`; `make_dirs_async` folded into `make_dirs_promised` | `sb-log/src/node_fs.rs` tests, `sb-log/tests/make_dirs.rs`, `a_copy_that_fails_takes_the_target_away` |
| 3 W7-UNI1 | open | one `generate_file` for the three single-file generators' path check, write and index | `replay.rs` (W7-UNI1), the `*_create` tests, `tree_change_index_tripwire.rs` |
| 4 other crates | open | one `truthy`, `uuid_v4`, `jsre::fixed`, `js_max`/`js_min`, `js_concat`/`js_join` in `sb-js` | each crate's replays, `sb-js/tests/shared_helpers.rs`, `a_uuid_keeps_every_other_bit` |
| 5 named for later | applies | nothing public that a record or `rust/plan/` names was removed | - |

### 1: nothing compares a file with freshly encoded bytes

- `grep -rnE "encodePng\b" src --include=*.ts` (tests aside): one definition, one call, the procedural draw.
- The PNG readers of the product (`classifyPngBytes`, `stampProcedural`/`isOwnRender`, the two
  sha256 comparisons of `sprite-generate.ts`) compare a file with a file, with itself, or decode it.
- `classifyPngBytes` falls back to the compressed size only when `measurePngContent` cannot decode.
  The tool draws 16 to 256 px RGBA8, which it always decodes.
- The replay compares every chunk byte for byte but `IDAT` (inflated, filter bytes included) and the
  procedural `tEXt` stamp, which holds a hash of the compressed data and is checked against the
  file's own. A PNG the case handed in is still compared as bytes.

### 2

`sb-workspace`, `sb-backup` and `sb-unity` each had `copyFile`. The three calls of the original are
one libuv function, so there is no argument. The backup's and the guard's copies gained what the
workspace's had: the source's times (an empty copy keeps them), its owner and group, and macOS's
word for a folder source.

### 3: why the unit is still near twice the original

About 1,900 of its code lines are the reader and evaluator of `ModuleSourceTemplates.cs`
(`csharp_subset/`), a one-to-one port of `module-templates.ts`. Most of the rest of the difference is
UTF-16 text built piece by piece and the coercions of unchecked input. No private code there is
unused (`clippy -D warnings`). Its copies of `truthy` and the regex compiler went with item 4.

The generators' path check, write and index stay in one function (`generate_file`): split in two,
the call of the code-index point leaves the function that validates the write target, which
`sb-workspace/tests/tree_change_index_tripwire.rs` (as the original's test) holds together.

### 4: looked at and left

- Unused crates in manifests: `async-trait` in `sb-session` and `sb-prompt` is used by tests only
  (one line each); `libsqlite3-sys` in `sb-sqlite` pins the SQLite version.
- Public items that only tests use: ports of the original's own exports (kept for the units that
  wire them), and `sb-js`'s `String.prototype` set (`replace_str`, `split_str`, ...).
- Copies under 30 lines in all: `base64_decode`, the two `transaction`, `join`, the two TLS set-ups,
  `tmpdir`, `error_text`.
- `sb-goals`, `sb-kernel`, `sb-acceptance`: not touched; their copies of these helpers remain.

## Independent check

A second reader compared every replaced copy with its replacement, ran `copy_file` and the recursive
`mkdir` against Node 26.15.0 on 6,040 random operations (no difference), and mutated the PNG
replay's header and filter byte (both caught). It added the compression test, the `generate_file`
helper and the `Math.max`/`min`, join and concat finds.

## Not done

- macOS was not run. `sb-log` was not built for Windows.
- `sb-goals`, `sb-kernel`, `sb-acceptance` are untouched (`sb-acceptance` lists `sb-proc` unused).

## Gates

On the tree with `origin/feat/rust-port` merged (fa1243495), Node 26.15.0: `cargo fmt --all --check`;
`cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace --no-fail-fast`
(11520 passed, 0 failed, 12 ignored); `npx vitest run src/tests/provider-key-literals.test.ts`
(3 passed).

## Code lines, without tests and comments

| item | file (`rust/crates/`) | before | after |
| --- | --- | ---: | ---: |
| 1 | `sb-unity/src/agents/tools/unity/deflate.rs` | 718 | 0 |
| 1 | `sb-unity/src/agents/tools/unity/mod.rs` | 17 | 16 |
| 1 | `sb-unity/src/agents/tools/unity/sprite_generate/png.rs` | 35 | 42 |
| 2 | `sb-backup/src/fs_safety.rs` | 250 | 229 |
| 2 | `sb-extensions/src/skills/mod.rs` | 89 | 89 |
| 2 | `sb-log/src/node_fs.rs` | 167 | 197 |
| 2 | `sb-providers/src/agents/providers/provider_model_catalog_store.rs` | 88 | 88 |
| 2 | `sb-unity/src/fsx.rs` | 200 | 175 |
| 2 | `sb-workspace/src/fsx.rs` | 202 | 147 |
| 3 | `sb-unity/src/agents/tools/strada/component_create.rs` | 218 | 183 |
| 3 | `sb-unity/src/agents/tools/strada/csharp_subset/syntax.rs` | 795 | 787 |
| 3 | `sb-unity/src/agents/tools/strada/generated_file.rs` | 65 | 116 |
| 3 | `sb-unity/src/agents/tools/strada/mediator_create.rs` | 202 | 167 |
| 3 | `sb-unity/src/agents/tools/strada/system_create.rs` | 491 | 456 |
| 4 | `sb-app/src/core/auto_updater/js.rs` | 74 | 68 |
| 4 | `sb-browser/src/agents/tools/browser_automation/js_value.rs` | 137 | 129 |
| 4 | `sb-budget/src/budget/owner.rs` | 174 | 165 |
| 4 | `sb-channels/src/channels/discord/bot/mod.rs` | 312 | 301 |
| 4 | `sb-channels/src/channels/discord/bot/slash.rs` | 454 | 446 |
| 4 | `sb-channels/src/channels/discord/rate_limiter.rs` | 193 | 180 |
| 4 | `sb-channels/src/channels/slack/app/lifecycle.rs` | 467 | 456 |
| 4 | `sb-channels/src/channels/slack/bolt/value.rs` | 59 | 51 |
| 4 | `sb-channels/src/channels/telegram/channel.rs` | 389 | 378 |
| 4 | `sb-codeintel/src/intelligence/code_quality/rules/mod.rs` | 61 | 55 |
| 4 | `sb-codeintel/src/intelligence/framework/framework_drift.rs` | 461 | 445 |
| 4 | `sb-codeintel/src/intelligence/framework/text.rs` | 31 | 22 |
| 4 | `sb-contracts/src/agents/multi/agent_types.rs` | 56 | 45 |
| 4 | `sb-contracts/src/learning/types/ids.rs` | 30 | 20 |
| 4 | `sb-devtools/src/scripts/ci/release_acceptance/machinery.rs` | 315 | 307 |
| 4 | `sb-extensions/src/agents/tools/dynamic/create_skill.rs` | 316 | 308 |
| 4 | `sb-extensions/src/skills/bundled/common.rs` | 78 | 62 |
| 4 | `sb-extensions/src/skills/skill_gating.rs` | 253 | 245 |
| 4 | `sb-js/src/js_string.rs` | 86 | 105 |
| 4 | `sb-js/src/json/mod.rs` | 162 | 172 |
| 4 | `sb-js/src/jsre/mod.rs` | 1052 | 1062 |
| 4 | `sb-js/src/lib.rs` | 40 | 42 |
| 4 | `sb-js/src/number.rs` | 267 | 281 |
| 4 | `sb-js/src/uuid.rs` | 0 | 14 |
| 4 | `sb-learning/src/agents/trajectory_replay_retriever.rs` | 245 | 239 |
| 4 | `sb-learning/src/host.rs` | 37 | 25 |
| 4 | `sb-learning/src/learning/chains/support.rs` | 73 | 60 |
| 4 | `sb-learning/src/learning/runtime_artifact_manager/artifact/action_payload.rs` | 85 | 76 |
| 4 | `sb-learning/src/learning/runtime_artifact_manager/artifact/materializer.rs` | 309 | 303 |
| 4 | `sb-learning/src/learning/scoring/confidence_scorer.rs` | 192 | 179 |
| 4 | `sb-log/src/api_key_redaction.rs` | 57 | 49 |
| 4 | `sb-log/src/logger/meta.rs` | 192 | 186 |
| 4 | `sb-log/src/secret_patterns.rs` | 449 | 441 |
| 4 | `sb-memory/src/memory/unified/agentdb_retrieval.rs` | 581 | 568 |
| 4 | `sb-memory/src/memory/unified/agentdb_sqlite/row.rs` | 461 | 453 |
| 4 | `sb-memory/src/memory/unified/consolidation_engine/merge_executor.rs` | 551 | 545 |
| 4 | `sb-memory/src/memory/unified/ids.rs` | 22 | 11 |
| 4 | `sb-nodehost/src/core/strada_mcp_tool_loader/adapter.rs` | 616 | 608 |
| 4 | `sb-prompt/src/agents/context/strada_knowledge/prompt_sections/deps.rs` | 229 | 220 |
| 4 | `sb-prompt/src/agents/context/strada_knowledge/prompt_sections/vault.rs` | 226 | 220 |
| 4 | `sb-prompt/src/agents/orchestrator_context_builder/context/assembler.rs` | 244 | 238 |
| 4 | `sb-prompt/src/js.rs` | 113 | 103 |
| 4 | `sb-providers/src/agents/providers/js_value.rs` | 119 | 94 |
| 4 | `sb-providers/src/agents/providers/jsv.rs` | 82 | 76 |
| 4 | `sb-providers/src/agents/providers/openai/chat_completions.rs` | 536 | 530 |
| 4 | `sb-providers/src/agents/providers/provider_outage.rs` | 148 | 142 |
| 4 | `sb-providers/src/agents/providers/selection/model_roster.rs` | 586 | 580 |
| 4 | `sb-providers/src/agents/providers/selection/model_shape.rs` | 303 | 295 |
| 4 | `sb-providers/src/agents/providers/uuid.rs` | 17 | 6 |
| 4 | `sb-providers/src/agents/review/codex_second_opinion.rs` | 813 | 804 |
| 4 | `sb-providers/src/common/openai_subscription_auth.rs` | 526 | 518 |
| 4 | `sb-providers/src/re.rs` | 31 | 23 |
| 4 | `sb-records/src/host.rs` | 30 | 18 |
| 4 | `sb-records/src/stored.rs` | 64 | 56 |
| 4 | `sb-retrieval/src/rag/docs/composite_rag_pipeline.rs` | 371 | 369 |
| 4 | `sb-retrieval/src/rag/embeddings/embedding_cache.rs` | 427 | 420 |
| 4 | `sb-retrieval/src/rag/hnsw/hnsw_vector_store/config.rs` | 75 | 69 |
| 4 | `sb-retrieval/src/rag/hnsw/hnsw_vector_store/persist/sidecar.rs` | 467 | 459 |
| 4 | `sb-retrieval/src/rag/rag_pipeline/retriever.rs` | 110 | 104 |
| 4 | `sb-retrieval/src/vault/dev_knowledge_writer.rs` | 389 | 383 |
| 4 | `sb-retrieval/src/vault/watcher/mod.rs` | 344 | 331 |
| 4 | `sb-rt/src/common/project_write_lock.rs` | 359 | 348 |
| 4 | `sb-security/src/channels/web/web_identity_store.rs` | 462 | 454 |
| 4 | `sb-security/src/re.rs` | 24 | 16 |
| 4 | `sb-session/src/agents/message.rs` | 207 | 199 |
| 4 | `sb-speech/src/agents/tools/speech_to_text.rs` | 542 | 534 |
| 4 | `sb-tools/src/agents/tools/js.rs` | 137 | 115 |
| 4 | `sb-tools/src/agents/tools/shell_guard/mod.rs` | 197 | 189 |
| 4 | `sb-unity/src/agents/style/style_analysis.rs` | 249 | 241 |
| 4 | `sb-unity/src/agents/tools/strada/input.rs` | 206 | 174 |
| 4 | `sb-unity/src/agents/tools/unity/asset_store_cloud.rs` | 727 | 714 |
| 4 | `sb-unity/src/agents/tools/unity/mesh_generate/organic.rs` | 209 | 197 |
| 4 | `sb-unity/src/agents/tools/unity/sprite_generate/prompt.rs` | 129 | 121 |
| 4 | `sb-unity/src/agents/tools/unity/sprite_generate/tool.rs` | 255 | 249 |
| 4 | `sb-unity/src/assets_local/local_model_runner/hf_cache.rs` | 132 | 128 |
| 4 | `sb-unity/src/assets_local/local_model_runner/queue.rs` | 419 | 410 |
| 4 | `sb-unity/src/assets_local/local_model_runner/validate.rs` | 55 | 50 |
| 4 | `sb-values/src/campaign/campaign_planner.rs` | 532 | 526 |
| 4 | `sb-verify/src/agents/autonomy/executed_tools.rs` | 131 | 125 |
| 4 | `sb-verify/src/agents/autonomy/loop/policy.rs` | 84 | 78 |
| 4 | `sb-verify/src/agents/autonomy/review_text.rs` | 107 | 98 |
| 4 | `sb-verify/src/agents/autonomy/task_planner.rs` | 409 | 398 |
| 4 | `sb-workspace/src/agents/multi/workspace_lease_manager/manager.rs` | 489 | 477 |
| 4 | `sb-workspace/src/re.rs` | 22 | 14 |
| all | 98 files | 25207 | 23707 |

- End: Sat Dec 26 11:05:14 UTC 2026
